//! Subjects, clocks and the conflict order (ADR 0055 design sections
//! 3.1.1-3.1.4, plan slice S46k).
//!
//! Which subjects each kind writes and reads is this module's convention,
//! the one plan slice S46m's authoring follows:
//!
//! | Kind | Writes | May read |
//! |---|---|---|
//! | `SPACE_CREATED` | `SPACE` | -- |
//! | `CHANNEL_CREATED` | `CHANNEL(c)` | -- |
//! | `TARGET_INVITE_CREATED` | `INVITE(own id)`, `JOIN_LINK(link)` (a limited link's) | `MEMBER(target)`, `SPACE_FIELD(history)`, `JOIN_LINK(link)` (an unlimited link's) |
//! | `TARGET_INVITE_ACCEPTED` | `MEMBER(target)`, `INVITE(invite)` | -- |
//! | `TARGET_INVITE_CANCELLED` | `INVITE(invite)` | -- |
//! | `CHANNEL_ACCESS_GRANTED` / `_REVOKED` | `ACCESS(c, grantee)` | -- |
//! | `CHANNEL_KEY_EPOCH`, `_SEALED` | `EPOCH(c, epoch)` | -- |
//! | `CATEGORY_*` | `CATEGORY(id)` | -- |
//! | `CHANNEL_PLACEMENT_SET` | `CHANNEL_FIELD(c, placement)` | -- |
//! | `CHANNEL_UPDATED` | `CHANNEL_FIELD(c, name)` and/or `(c, topic)` | -- |
//! | `CHANNEL_ARCHIVED` | `CHANNEL_ARCHIVED(c)` | -- |
//! | Space settings | `SPACE_FIELD(f)` | -- |
//! | `SPACE_ARCHIVED` | `SPACE_ARCHIVED` | -- |
//! | `MESSAGE_PINNED` / `_UNPINNED` | `PIN(c, message)` | -- |
//! | `DENIAL`, `OBSERVED_UNBAN` | `MEMBER(subject)` | `ADMIN(*)` (a denial) |
//! | `DEVICE_REVOKED` | `DEVICE(account, device, generation)` | -- |
//! | `ROLE_DEFINED` / `_UPDATED` / `_DELETED` | `ROLE(role)` | `ASSIGN(*, role)` (an update) |
//! | `ROLE_ASSIGNED` | `ASSIGN(inc, role)` | `ROLE(role)`, `ADMIN(inc)`, `SPACE_FIELD(owner)` |
//! | `ROLE_UNASSIGNED` | `ASSIGN(inc, role)` | `ADMIN(inc)` |
//! | `ADMIN_APPOINTED` / `_REMOVED` | `ADMIN(incarnation)` | -- |
//! | `OWNERSHIP_OFFERED` | `SPACE_FIELD(owner)` | -- |
//! | `WORD_FILTER_SET` | `SPACE_FIELD(word filter)` | -- |
//! | `WORD_FILTER_ENTRIES_SET` | `WORD_FILTER_PAGE(page)` | -- |
//! | `MESSAGE_APPROVED` | `APPROVAL(c, revision)` | -- |
//! | `MEMBER_PURGED` | -- | `ADMIN(*)` |
//! | `CONTENT_PRUNED` | -- | -- |
//! | `CHANNEL_SLOW_MODE_SET` | `CHANNEL_FIELD(c, slow mode)` | -- |
//! | `CHANNEL_APP_SET` | `CHANNEL_FIELD(c, app)` | -- |
//! | `NEW_MEMBER_WAIT_SET` | `SPACE_FIELD(new-member wait)` | -- |
//! | `MEMBER_TIMED_OUT` | -- | `ADMIN(*)` |
//! | `SPACE_JOIN_GUARD_SET` | `SPACE_FIELD(join guard)` | -- |
//! | `JOIN_LINK_CREATED` | `JOIN_LINK(own id)` | -- |
//! | `JOIN_LINK_REVOKED` | `JOIN_LINK(link)` | -- |
//! | `SPACE_SOUND_ADDED` | `SOUND(own id)` | -- |
//! | `SPACE_SOUND_UPDATED` / `_REMOVED` | `SOUND(sound)` | -- |
//! | `SPACE_PERSONAL_SOUNDS_SET` | `SPACE_FIELD(personal sounds)` | -- |
//! | `THREAD_CREATED` | `THREAD(own id)` | -- |
//! | `THREAD_UPDATED` | `THREAD(thread)` | -- |
//! | `FORUM_TAGS_SET` | `CHANNEL_FIELD(c, forum tags)` | -- |
//! | `ONBOARDING_SET` | `SPACE_FIELD(onboarding)` | -- |
//! | `ONBOARDING_ACCEPTED` | `ONBOARDED(incarnation)` | -- |
//!
//! An invite minted through a join link (6e E1) writes the link's subject
//! when the link has a use limit, so a later invite's clock shows every use
//! it had seen, and only reads it otherwise: an unlimited link's subject
//! holds its creation and revocations alone, however many join through it.
//!
//! A sealed key names the epoch it seals as its subject until plan slice
//! S46a moves sealed keys into writer lanes.
//!
//! A record this build cannot apply (P-FORWARD-COMPAT slice 4) writes and
//! reads whatever its header says, unchecked against its action: its clocks
//! are checked as any record's, so a later record superseding it is judged
//! as usual, and a subject this build does not know forms a bucket nothing
//! reads.

use hub_core::room_permission_controls::RoomPermissionOverrideTarget;
use std::{collections::BTreeMap, sync::Arc};

use hub_core::{
    channel_key_epoch::derive_channel_key_epoch_id,
    ids::{
        AccountId, ChainRef, ChannelKeyEpochId, DeviceId, RoomCategoryId, RoomChannelId,
        RoomOperationId,
    },
    room_category::derive_room_category_id,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomChannelAccessGrantee, RoomScopedControlKind,
        RoomScopedUnknownAction,
    },
    room_scoped_governance::{
        ChannelField, GovernanceHeader, SpaceField, SubjectKey, UnknownSubjectBody,
    },
    room_scoped_operation::SignedRoomScopedOperation,
};

use super::{
    GovernanceRejectReason,
    graph::{Graph, NodeId, Watch},
    sharded::Sharded,
};

/// A [`SubjectKey`] the evaluator can order and index: the same subject,
/// with every field comparable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SubjectId {
    Space,
    SpaceField(u16),
    SpaceArchived,
    Member(AccountId),
    Invite(RoomOperationId),
    Role(RoomOperationId),
    Assign(RoomOperationId, RoomOperationId),
    Admin(RoomOperationId),
    Category(RoomCategoryId),
    Channel(RoomChannelId),
    ChannelField(RoomChannelId, u16),
    ChannelArchived(RoomChannelId),
    Access(RoomChannelId, GranteeId),
    Epoch(RoomChannelId, ChannelKeyEpochId),
    Pin(RoomChannelId, RoomOperationId),
    WordFilterPage(u8),
    AutoModDomainPage(u8),
    Approval(RoomChannelId, RoomOperationId),
    Everyone,
    Override(RoomChannelId, RoomPermissionOverrideTarget),
    /// ADR 0061: one target's override of a category.
    CategoryOverride(RoomCategoryId, RoomPermissionOverrideTarget),
    JoinLink(RoomOperationId),
    /// ADR 0062 R3: the fixes of one removed device's past.
    DevicePast(AccountId, DeviceId, u32),
    /// Soundboard design 2.3: one sound of the Space's pack.
    Sound(RoomOperationId),
    /// docs/design/threads.md: one thread's settings.
    Thread(RoomOperationId),
    /// Space onboarding: one membership incarnation's acceptance.
    Onboarded(RoomOperationId),
    Unknown(u16, UnknownSubjectBody),
}

/// A [`RoomChannelAccessGrantee`] the evaluator can order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum GranteeId {
    Member(AccountId, RoomOperationId),
    Role(RoomOperationId),
    Everyone,
}

impl GranteeId {
    pub(super) fn of(grantee: RoomChannelAccessGrantee) -> Self {
        match grantee {
            RoomChannelAccessGrantee::Member {
                account_id,
                membership_operation_id,
            } => Self::Member(account_id, membership_operation_id),
            RoomChannelAccessGrantee::Role { role_id } => Self::Role(role_id),
            RoomChannelAccessGrantee::Everyone => Self::Everyone,
        }
    }
}

/// The subject every ownership offer, acceptance and close writes (ADR
/// 0063).
pub(super) const OWNER: SubjectId = SubjectId::SpaceField(SpaceField::Owner.code());

impl SubjectId {
    pub(super) fn of(key: &SubjectKey) -> Self {
        match *key {
            SubjectKey::Space => Self::Space,
            SubjectKey::SpaceField(field) => Self::SpaceField(field.code()),
            SubjectKey::SpaceArchived => Self::SpaceArchived,
            SubjectKey::Member(account_id) => Self::Member(account_id),
            SubjectKey::Invite(invite_id) => Self::Invite(invite_id),
            SubjectKey::Role(role_id) => Self::Role(role_id),
            SubjectKey::Assign {
                membership_operation_id,
                role_id,
            } => Self::Assign(membership_operation_id, role_id),
            SubjectKey::Admin(membership) => Self::Admin(membership),
            SubjectKey::Category(category_id) => Self::Category(category_id),
            SubjectKey::Channel(channel_id) => Self::Channel(channel_id),
            SubjectKey::ChannelField { channel_id, field } => {
                Self::ChannelField(channel_id, field.code())
            }
            SubjectKey::ChannelArchived(channel_id) => Self::ChannelArchived(channel_id),
            SubjectKey::Access {
                channel_id,
                grantee,
            } => Self::Access(channel_id, GranteeId::of(grantee)),
            SubjectKey::Epoch {
                channel_id,
                epoch_id,
            } => Self::Epoch(channel_id, epoch_id),
            SubjectKey::DevicePast {
                account_id,
                device_id,
                device_generation,
            } => Self::DevicePast(account_id, device_id, device_generation),
            SubjectKey::Pin {
                channel_id,
                message_create_operation_id,
            } => Self::Pin(channel_id, message_create_operation_id),
            SubjectKey::WordFilterPage(page) => Self::WordFilterPage(page),
            SubjectKey::AutoModDomainPage(page) => Self::AutoModDomainPage(page),
            SubjectKey::Approval {
                channel_id,
                revision_operation_id,
            } => Self::Approval(channel_id, revision_operation_id),
            SubjectKey::Everyone => Self::Everyone,
            SubjectKey::PermissionOverride { channel_id, target } => {
                Self::Override(channel_id, target)
            }
            SubjectKey::CategoryPermissionOverride {
                category_id,
                target,
            } => Self::CategoryOverride(category_id, target),
            SubjectKey::JoinLink(link) => Self::JoinLink(link),
            SubjectKey::Sound(sound_id) => Self::Sound(sound_id),
            SubjectKey::Thread(thread_id) => Self::Thread(thread_id),
            SubjectKey::Onboarded(membership) => Self::Onboarded(membership),
            SubjectKey::Unknown { tag, body } => Self::Unknown(tag, body),
        }
    }

    /// The families of subjects this one belongs to, beside itself.
    pub(super) fn families(self) -> Vec<Watch> {
        match self {
            Self::Assign(membership, role_id) => {
                vec![Watch::AssignOf(membership), Watch::RoleHolders(role_id)]
            }
            Self::Access(channel_id, GranteeId::Role(role_id)) => {
                vec![Watch::AccessOf(channel_id), Watch::RoleTargets(role_id)]
            }
            Self::Access(channel_id, _) => vec![Watch::AccessOf(channel_id)],
            Self::Override(channel_id, RoomPermissionOverrideTarget::Role { role_id }) => {
                vec![Watch::OverridesOf(channel_id), Watch::RoleTargets(role_id)]
            }
            Self::Override(channel_id, _) => vec![Watch::OverridesOf(channel_id)],
            Self::CategoryOverride(category_id, RoomPermissionOverrideTarget::Role { role_id }) => {
                vec![
                    Watch::CategoryOverridesOf(category_id),
                    Watch::RoleTargets(role_id),
                ]
            }
            Self::CategoryOverride(category_id, _) => {
                vec![Watch::CategoryOverridesOf(category_id)]
            }
            Self::Epoch(_, epoch_id) => vec![Watch::EpochId(epoch_id)],
            _ => Vec::new(),
        }
    }
}

/// Whether a kind is a loss or a channel's record of one, which gets a
/// frontier when it becomes present. An ownership acceptance is the offering
/// account's loss of ownership (ADR 0063); an offer is no loss.
#[must_use]
pub fn is_loss(action: &DecodedRoomScopedControlAction) -> bool {
    matches!(
        action,
        DecodedRoomScopedControlAction::Denial(_)
            | DecodedRoomScopedControlAction::RoleUnassigned(_)
            | DecodedRoomScopedControlAction::RoleUpdated(_)
            | DecodedRoomScopedControlAction::RoleDeleted(_)
            | DecodedRoomScopedControlAction::AdminRemoved(_)
            | DecodedRoomScopedControlAction::ChannelAccessRevoked(_)
            | DecodedRoomScopedControlAction::OwnershipAccepted(_)
            | DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(_)
            | DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(_)
            | DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(_)
    )
}

/// Whether `action` is dated no earlier than its author's previous record on its chain and
/// than what it names, as a loss is (ADR 0066 section 7): a loss, and a setting judged by
/// signed time against records signed after it -- a join guard version (GOV-01) or an
/// onboarding version (GOV-10) -- so none reaches back past what its author already signed.
#[must_use]
pub fn is_clock_bounded(action: &DecodedRoomScopedControlAction) -> bool {
    is_loss(action)
        || matches!(
            action,
            DecodedRoomScopedControlAction::SpaceJoinGuardSet(_)
                | DecodedRoomScopedControlAction::OnboardingSet(_)
        )
}

/// Hostile audit GV-1: whether `action` removes content -- a purge or a prune -- which the
/// owner may void like a loss, though it takes no grant from anyone.
pub fn is_content_removal(action: &DecodedRoomScopedControlAction) -> bool {
    matches!(
        action,
        DecodedRoomScopedControlAction::MemberPurged(_)
            | DecodedRoomScopedControlAction::ContentPruned(_)
    )
}

/// Whether the Space owner may void `action` (ADR 0066 section 7): any loss but a member's own
/// leave and an ownership acceptance, a purge or prune (hostile audit GV-1), and a setting or
/// fix that reaches back over records signed before it: a join guard version (GOV-01), an
/// onboarding version (GOV-10) and a fix of a removed device's past (GOV-02).
pub fn is_voidable(action: &DecodedRoomScopedControlAction) -> bool {
    is_content_removal(action)
        || matches!(
            action,
            DecodedRoomScopedControlAction::SpaceJoinGuardSet(_)
                | DecodedRoomScopedControlAction::OnboardingSet(_)
                | DecodedRoomScopedControlAction::DevicePastFixed(_)
        )
        || (is_loss(action)
            && !matches!(action, DecodedRoomScopedControlAction::OwnershipAccepted(_))
            && !matches!(
                action,
                DecodedRoomScopedControlAction::Denial(denial)
                    if denial.kind == hub_core::room_scoped_control::RoomScopedDenialKind::MEMBER_LEFT
            ))
}

/// Every operation id an action names.
pub(crate) fn action_references(action: &DecodedRoomScopedControlAction) -> Vec<RoomOperationId> {
    use DecodedRoomScopedControlAction as Action;
    match action {
        Action::Denial(denial) => denial.grant_operation_id.into_iter().collect(),
        Action::ObservedUnban(unban) => unban.observed_ban_ids.as_slice().to_vec(),
        Action::ChannelAccessGranted(grant) => match grant.grantee {
            RoomChannelAccessGrantee::Member {
                membership_operation_id,
                ..
            } => vec![membership_operation_id],
            RoomChannelAccessGrantee::Role { role_id } => vec![role_id],
            RoomChannelAccessGrantee::Everyone => Vec::new(),
        },
        Action::TargetInviteAccepted(acceptance) => vec![acceptance.invite_operation_id],
        Action::TargetInviteCancelled(cancellation) => vec![cancellation.invite_operation_id],
        Action::RoleUpdated(update) => vec![update.role_id],
        Action::RoleDeleted(deletion) => vec![deletion.role_id],
        Action::RoleAssigned(assignment) => vec![
            assignment.role_id,
            assignment.subject_membership_operation_id,
        ],
        Action::RoleUnassigned(unassignment) => vec![unassignment.assignment_operation_id],
        Action::AdminAppointed(appointment) => vec![appointment.subject_membership_operation_id],
        Action::AdminRemoved(removal) => vec![removal.appointment_operation_id],
        Action::ChannelAccessRevoked(revocation) => vec![revocation.grant_operation_id],
        Action::MessageUnpinned(unpin) => vec![unpin.pin_operation_id],
        Action::OwnershipOffered(offer) => vec![offer.new_owner_membership_operation_id],
        Action::OwnershipAccepted(acceptance) => vec![acceptance.offer_operation_id],
        Action::OwnershipOfferClosed(close) => vec![close.offer_operation_id],
        Action::ChannelPermissionOverrideSet(action) => match action.target {
            RoomPermissionOverrideTarget::Role { role_id } => vec![role_id],
            _ => Vec::new(),
        },
        Action::CategoryPermissionOverrideSet(action) => match action.target {
            RoomPermissionOverrideTarget::Role { role_id } => vec![role_id],
            _ => Vec::new(),
        },
        Action::ChannelKeyEpoch(epoch) => epoch
            .ext
            .audience
            .and_then(|b| b.operation)
            .into_iter()
            .collect(),
        Action::GovernanceCheckpoint(checkpoint) => checkpoint.previous.into_iter().collect(),
        Action::TargetInviteCreated(invite) => invite.ext.link.into_iter().collect(),
        Action::JoinLinkRevoked(revocation) => vec![revocation.link_operation_id],
        Action::LossVoided(void) => vec![void.loss_operation_id],
        Action::SpaceSoundUpdated(update) => vec![update.sound_id],
        Action::SpaceSoundRemoved(removal) => vec![removal.sound_id],
        Action::OnboardingAccepted(accepted) => vec![accepted.membership_operation_id],
        Action::OnboardingSet(_) | Action::CreationBucketOpened(_) => Vec::new(),
        Action::ThreadUpdated(update) => vec![update.thread_id],
        Action::ThreadCreated(_) | Action::ForumTagsSet(_) => Vec::new(),
        Action::SpaceCreated(_)
        | Action::ChannelCreated(_)
        | Action::JoinLinkCreated(_)
        | Action::SpaceSoundAdded(_)
        | Action::SpacePersonalSoundsSet(_)
        | Action::CategoryCreated(_)
        | Action::CategoryUpdated(_)
        | Action::CategoryArchived(_)
        | Action::ChannelPlacementSet(_)
        | Action::SpaceAvatarSet(_)
        | Action::SpaceJoinPolicySet(_)
        | Action::SpaceInfrastructureSet(_)
        | Action::RoleDefined(_)
        | Action::SpaceHistoryPolicySet(_)
        | Action::ChannelUpdated(_)
        | Action::ChannelArchived(_)
        | Action::SpaceUpdated(_)
        | Action::SpaceArchived(_)
        | Action::MessagePinned(_)
        | Action::WordFilterSet(_)
        | Action::WordFilterEntriesSet(_)
        | Action::AutoModSet(_)
        | Action::AutoModLinkDomainsSet(_)
        | Action::MessageApproved(_)
        | Action::SpaceEveryonePermissionsSet(_)
        | Action::MemberPurged(_)
        | Action::DevicePastFixed(_)
        | Action::ContentPruned(_)
        | Action::ChannelSlowModeSet(_)
        | Action::ChannelAppSet(_)
        | Action::NewMemberWaitSet(_)
        | Action::MemberTimedOut(_)
        | Action::SpaceJoinGuardSet(_)
        | Action::ChannelPermissionSyncSet(_)
        | Action::Unknown(_) => Vec::new(),
    }
}

/// The records an action's implied subjects are read off: an unassignment's
/// assignment, an Admin removal's appointment, an access revocation's grant
/// and an unpin's pin. They must be stored before the record is checked.
pub(super) fn subject_references(action: &DecodedRoomScopedControlAction) -> Vec<RoomOperationId> {
    use DecodedRoomScopedControlAction as Action;
    match action {
        Action::ChannelKeyEpoch(epoch) => epoch
            .ext
            .audience
            .and_then(|b| b.operation)
            .into_iter()
            .collect(),
        Action::RoleUnassigned(unassignment) => vec![unassignment.assignment_operation_id],
        Action::AdminRemoved(removal) => vec![removal.appointment_operation_id],
        Action::ChannelAccessRevoked(revocation) => vec![revocation.grant_operation_id],
        Action::MessageUnpinned(unpin) => vec![unpin.pin_operation_id],
        // 6e E1: whether a link invite writes its link's subject or only
        // reads it depends on the link.
        Action::TargetInviteCreated(invite) => invite.ext.link.into_iter().collect(),
        Action::JoinLinkRevoked(revocation) => vec![revocation.link_operation_id],
        Action::LossVoided(void) => vec![void.loss_operation_id],
        _ => Vec::new(),
    }
}

/// The subjects `operation`, whose action is `action`, writes by this
/// module's convention; `named` reads a record the action or the header
/// names. `None` when a
/// record they are read off is missing or of the wrong kind, and for an
/// action this build does not know.
pub(crate) fn implied_subject_keys<'a>(
    operation: &SignedRoomScopedOperation,
    action: &DecodedRoomScopedControlAction,
    named: impl Fn(RoomOperationId) -> Option<&'a DecodedRoomScopedControlAction>,
) -> Option<Vec<SubjectKey>> {
    use DecodedRoomScopedControlAction as Action;
    let body = &operation.unsigned.id_body;
    let channel = body.scope.channel_id;
    let field_of = |field: ChannelField| {
        Some(SubjectKey::ChannelField {
            channel_id: channel?,
            field,
        })
    };
    let access = |grantee: RoomChannelAccessGrantee| {
        Some(SubjectKey::Access {
            channel_id: channel?,
            grantee,
        })
    };
    let writes = match action {
        Action::SpaceCreated(_) => vec![SubjectKey::Space],
        Action::ChannelCreated(_) => vec![SubjectKey::Channel(channel?)],
        Action::TargetInviteCreated(invite) => {
            let mut writes = vec![SubjectKey::Invite(operation.unsigned.operation_id)];
            if let Some(link) = invite.ext.link
                && limited_link(named(link)?)
            {
                writes.push(SubjectKey::JoinLink(link));
            }
            writes
        }
        Action::TargetInviteAccepted(acceptance) => vec![
            SubjectKey::Member(acceptance.target_account_id),
            SubjectKey::Invite(acceptance.invite_operation_id),
        ],
        Action::TargetInviteCancelled(cancellation) => {
            vec![SubjectKey::Invite(cancellation.invite_operation_id)]
        }
        Action::ChannelAccessGranted(grant) => vec![access(grant.grantee)?],
        Action::ChannelAccessRevoked(revocation) => match named(revocation.grant_operation_id)? {
            Action::ChannelAccessGranted(grant) => vec![access(grant.grantee)?],
            _ => return None,
        },
        // P-KEY-BUNDLE: the epoch's line, a channel's or the Space's.
        Action::ChannelKeyEpoch(announcement) => vec![SubjectKey::Epoch {
            channel_id: announcement.epoch.channel_id,
            epoch_id: derive_channel_key_epoch_id(&announcement.epoch).ok()?,
        }],
        Action::CategoryCreated(creation) => vec![SubjectKey::Category(
            derive_room_category_id(&creation.category).ok()?,
        )],
        Action::CategoryUpdated(update) => vec![SubjectKey::Category(update.category_id)],
        Action::CategoryArchived(archive) => vec![SubjectKey::Category(archive.category_id)],
        Action::ChannelPlacementSet(_) => vec![field_of(ChannelField::Placement)?],
        Action::SpaceAvatarSet(_) => vec![SubjectKey::SpaceField(SpaceField::Avatar)],
        Action::SpaceJoinPolicySet(_) => vec![SubjectKey::SpaceField(SpaceField::JoinPolicy)],
        Action::SpaceInfrastructureSet(_) => {
            vec![SubjectKey::SpaceField(SpaceField::Infrastructure)]
        }
        Action::SpaceHistoryPolicySet(_) => {
            vec![SubjectKey::SpaceField(SpaceField::HistoryPolicy)]
        }
        Action::SpaceUpdated(update) => {
            let mut writes = Vec::new();
            if update.name.is_some() {
                writes.push(SubjectKey::SpaceField(SpaceField::Name));
            }
            if update.description.is_some() {
                writes.push(SubjectKey::SpaceField(SpaceField::Description));
            }
            if update.ext.giphy_rating.is_some() {
                writes.push(SubjectKey::SpaceField(SpaceField::GiphyRating));
            }
            if update.ext.banner.is_some() {
                writes.push(SubjectKey::SpaceField(SpaceField::Banner));
            }
            writes
        }
        Action::ChannelUpdated(update) => {
            let mut writes = Vec::new();
            if update.name.is_some() {
                writes.push(field_of(ChannelField::Name)?);
            }
            if update.topic.is_some() {
                writes.push(field_of(ChannelField::Topic)?);
            }
            if update.icon.is_some() {
                writes.push(field_of(ChannelField::Icon)?);
            }
            if update.ext.chat.is_some() {
                writes.push(field_of(ChannelField::Chat)?);
            }
            if update.ext.cover.is_some() {
                writes.push(field_of(ChannelField::Cover)?);
            }
            writes
        }
        Action::ChannelArchived(_) => vec![SubjectKey::ChannelArchived(channel?)],
        Action::SpaceArchived(_) => vec![SubjectKey::SpaceArchived],
        Action::MessagePinned(pin) => vec![SubjectKey::Pin {
            channel_id: channel?,
            message_create_operation_id: pin.message_create_operation_id,
        }],
        Action::MessageUnpinned(unpin) => match named(unpin.pin_operation_id)? {
            Action::MessagePinned(pin) => vec![SubjectKey::Pin {
                channel_id: channel?,
                message_create_operation_id: pin.message_create_operation_id,
            }],
            _ => return None,
        },
        Action::Denial(denial) => vec![SubjectKey::Member(denial.subject_account_id)],
        Action::ObservedUnban(unban) => vec![SubjectKey::Member(unban.subject_account_id)],
        Action::DevicePastFixed(fix) => vec![SubjectKey::DevicePast {
            account_id: fix.subject_account_id,
            device_id: fix.device_id,
            device_generation: fix.device_generation,
        }],
        Action::RoleDefined(_) => vec![SubjectKey::Role(operation.unsigned.operation_id)],
        Action::RoleUpdated(update) => vec![SubjectKey::Role(update.role_id)],
        Action::RoleDeleted(deletion) => vec![SubjectKey::Role(deletion.role_id)],
        Action::RoleAssigned(assignment) => vec![SubjectKey::Assign {
            membership_operation_id: assignment.subject_membership_operation_id,
            role_id: assignment.role_id,
        }],
        Action::RoleUnassigned(unassignment) => {
            match named(unassignment.assignment_operation_id)? {
                Action::RoleAssigned(assignment) => vec![SubjectKey::Assign {
                    membership_operation_id: assignment.subject_membership_operation_id,
                    role_id: assignment.role_id,
                }],
                _ => return None,
            }
        }
        Action::AdminAppointed(appointment) => {
            vec![SubjectKey::Admin(
                appointment.subject_membership_operation_id,
            )]
        }
        Action::AdminRemoved(removal) => match named(removal.appointment_operation_id)? {
            Action::AdminAppointed(appointment) => {
                vec![SubjectKey::Admin(
                    appointment.subject_membership_operation_id,
                )]
            }
            _ => return None,
        },
        // ADR 0063: every title record of the Space writes its owner field.
        Action::OwnershipOffered(_)
        | Action::OwnershipAccepted(_)
        | Action::OwnershipOfferClosed(_) => vec![SubjectKey::SpaceField(SpaceField::Owner)],
        Action::WordFilterSet(_) => vec![SubjectKey::SpaceField(SpaceField::WordFilter)],
        Action::WordFilterEntriesSet(set) => vec![SubjectKey::WordFilterPage(set.page)],
        Action::AutoModSet(_) => vec![SubjectKey::SpaceField(SpaceField::AutoMod)],
        Action::AutoModLinkDomainsSet(set) => {
            vec![SubjectKey::AutoModDomainPage(set.page)]
        }
        Action::MessageApproved(approval) => vec![SubjectKey::Approval {
            channel_id: channel?,
            revision_operation_id: approval.revision_operation_id,
        }],
        Action::SpaceEveryonePermissionsSet(_) => vec![SubjectKey::Everyone],
        Action::ChannelPermissionOverrideSet(action) => vec![SubjectKey::PermissionOverride {
            channel_id: channel?,
            target: action.target,
        }],
        Action::CategoryPermissionOverrideSet(action) => {
            vec![SubjectKey::CategoryPermissionOverride {
                category_id: action.category_id,
                target: action.target,
            }]
        }
        Action::ChannelPermissionSyncSet(_) => vec![field_of(ChannelField::PermissionSync)?],
        Action::GovernanceCheckpoint(_) => vec![checkpoint_subject(channel)],
        // P-MODERATION-SCALE: a purge and a prune are events, writing no
        // subject; slow mode and the new-member wait are settings.
        Action::MemberPurged(_)
        | Action::ContentPruned(_)
        | Action::LossVoided(_)
        | Action::MemberTimedOut(_)
        | Action::CreationBucketOpened(_) => Vec::new(),
        Action::ChannelSlowModeSet(_) => vec![field_of(ChannelField::SlowMode)?],
        Action::ChannelAppSet(_) => vec![field_of(ChannelField::App)?],
        Action::NewMemberWaitSet(_) => vec![SubjectKey::SpaceField(SpaceField::NewMemberWait)],
        Action::SpaceJoinGuardSet(_) => vec![SubjectKey::SpaceField(SpaceField::JoinGuard)],
        Action::JoinLinkCreated(_) => vec![SubjectKey::JoinLink(operation.unsigned.operation_id)],
        Action::JoinLinkRevoked(revocation) => {
            vec![SubjectKey::JoinLink(revocation.link_operation_id)]
        }
        Action::SpaceSoundAdded(_) => vec![SubjectKey::Sound(operation.unsigned.operation_id)],
        Action::SpaceSoundUpdated(update) => vec![SubjectKey::Sound(update.sound_id)],
        Action::SpaceSoundRemoved(removal) => vec![SubjectKey::Sound(removal.sound_id)],
        Action::SpacePersonalSoundsSet(_) => {
            vec![SubjectKey::SpaceField(SpaceField::PersonalSounds)]
        }
        Action::ThreadCreated(_) => vec![SubjectKey::Thread(operation.unsigned.operation_id)],
        Action::ThreadUpdated(update) => vec![SubjectKey::Thread(update.thread_id)],
        Action::ForumTagsSet(_) => vec![field_of(ChannelField::ForumTags)?],
        Action::OnboardingSet(_) => vec![SubjectKey::SpaceField(SpaceField::Onboarding)],
        Action::OnboardingAccepted(accepted) => {
            vec![SubjectKey::Onboarded(accepted.membership_operation_id)]
        }
        Action::Unknown(_) => return None,
    };
    Some(writes)
}

/// Whether `link`, the action a link invite names (6e E1), is a join link
/// with a use limit, whose subject the invite writes; any other action makes
/// the invite only read it, and its rule refuses it.
pub(crate) fn limited_link(link: &DecodedRoomScopedControlAction) -> bool {
    matches!(
        link,
        DecodedRoomScopedControlAction::JoinLinkCreated(created) if created.max_uses.is_some()
    )
}

/// The subjects a stored record's action implies it writes (see
/// [`implied_subject_keys`]).
fn implied_writes(graph: &Graph, node: NodeId) -> Option<Vec<SubjectId>> {
    let record = &graph.nodes[node];
    let named = |operation_id: RoomOperationId| {
        graph
            .get(operation_id)
            .map(|named| &graph.nodes[named].action)
    };
    let keys = implied_subject_keys(&record.operation, &record.action, named)?;
    Some(keys.iter().map(SubjectId::of).collect())
}

/// Whether a record's kind may read `subject`.
fn read_allowed(action: &DecodedRoomScopedControlAction, subject: SubjectId) -> bool {
    use DecodedRoomScopedControlAction as Action;
    match (action, subject) {
        (Action::ChannelKeyEpoch(epoch), SubjectId::Epoch(channel, id)) => epoch
            .ext
            .audience
            .is_some_and(|b| b.operation.is_some() && b.channel == channel && b.epoch == id),
        (Action::TargetInviteCreated(invite), SubjectId::Member(account_id)) => {
            invite.target_account_id == account_id
        }
        (Action::TargetInviteCreated(_), SubjectId::SpaceField(field)) => {
            field == SpaceField::HistoryPolicy.code()
        }
        (Action::TargetInviteCreated(invite), SubjectId::JoinLink(link)) => {
            invite.ext.link == Some(link)
        }
        (
            Action::Denial(_) | Action::MemberPurged(_) | Action::MemberTimedOut(_),
            SubjectId::Admin(_),
        ) => true,
        (Action::RoleUpdated(update), SubjectId::Assign(_, role_id)) => update.role_id == role_id,
        (Action::ChannelPermissionOverrideSet(action), SubjectId::Role(role_id)) => {
            matches!(action.target, RoomPermissionOverrideTarget::Role { role_id: target } if target == role_id)
        }
        (Action::CategoryPermissionOverrideSet(action), SubjectId::Role(role_id)) => {
            matches!(action.target, RoomPermissionOverrideTarget::Role { role_id: target } if target == role_id)
        }
        (Action::RoleAssigned(assignment), SubjectId::Role(role_id)) => {
            assignment.role_id == role_id
        }
        (Action::RoleAssigned(assignment), SubjectId::Admin(membership)) => {
            assignment.subject_membership_operation_id == membership
        }
        (Action::RoleAssigned(_), subject) => subject == OWNER,
        (Action::RoleUnassigned(_), SubjectId::Admin(_)) => true,
        _ => false,
    }
}

/// `action` as the record with `header` states it. A personal sounds setting
/// whose header writes anything but that setting, or reads anything, sets
/// nothing. 0.0.2 stores it, so it is kept as a record this build cannot
/// apply instead of refused by [`check_subjects`] (see the parent module's
/// documentation).
pub(super) fn as_headed(
    action: DecodedRoomScopedControlAction,
    header: &GovernanceHeader,
) -> DecodedRoomScopedControlAction {
    let sets_it = header.reads.is_empty()
        && matches!(
            header.writes.as_slice(),
            [write] if write.subject == SubjectKey::SpaceField(SpaceField::PersonalSounds)
        );
    match action {
        DecodedRoomScopedControlAction::SpacePersonalSoundsSet(_) if !sets_it => {
            DecodedRoomScopedControlAction::Unknown(RoomScopedUnknownAction::of_kind(
                RoomScopedControlKind::SPACE_PERSONAL_SOUNDS_SET,
            ))
        }
        action => action,
    }
}

/// A present-to-be record's header writes exactly the subjects its action
/// implies and reads only subjects its kind may consult. A record this build
/// cannot apply states what it writes and reads itself (see the module
/// documentation).
pub(super) fn check_subjects(graph: &Graph, node: NodeId) -> Result<(), GovernanceRejectReason> {
    let record = &graph.nodes[node];
    if matches!(record.action, DecodedRoomScopedControlAction::Unknown(_)) {
        return Ok(());
    }
    let mut implied = implied_writes(graph, node).ok_or(GovernanceRejectReason::SubjectMismatch)?;
    let mut written: Vec<SubjectId> = record
        .header
        .writes
        .as_slice()
        .iter()
        .map(|write| SubjectId::of(&write.subject))
        .collect();
    implied.sort_unstable();
    written.sort_unstable();
    if implied != written {
        return Err(GovernanceRejectReason::SubjectMismatch);
    }
    let reads_allowed = record
        .header
        .reads
        .as_slice()
        .iter()
        .all(|read| read_allowed(&record.action, SubjectId::of(&read.subject)));
    if !reads_allowed {
        return Err(GovernanceRejectReason::SubjectMismatch);
    }
    Ok(())
}

/// How many entries a derived clock keeps inline; above this it is sharded.
pub(crate) const DERIVED_CLOCK_INLINE: usize = 16;

/// A subject's clock as the evaluator derives it from the heads a record
/// names (design note 25, W2): the pointwise maximum of their clocks, plus a
/// write's own dot. No clock is stated on the wire.
#[derive(Clone, Debug)]
pub(crate) struct DerivedClock {
    entries: ClockEntries,
}

/// Clocks compare by their contents, whichever of the two storage forms holds
/// them: an inline and a wide clock with the same entries are one clock.
impl PartialEq for DerivedClock {
    fn eq(&self, other: &Self) -> bool {
        self.entries().eq(other.entries())
    }
}

impl Eq for DerivedClock {}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ClockEntries {
    /// Up to [`DERIVED_CLOCK_INLINE`] entries, shared whole.
    Inline(Arc<[(ChainRef, u64)]>),
    /// More entries, split into parts a write copies one of.
    Wide(Sharded<ChainRef, u64>),
}

impl Default for ClockEntries {
    fn default() -> Self {
        Self::Inline(Arc::from(Vec::new()))
    }
}

impl DerivedClock {
    /// A clock holding `entries`, ascending, inline when few enough.
    pub(crate) fn from_entries(entries: BTreeMap<ChainRef, u64>) -> Self {
        if entries.len() <= DERIVED_CLOCK_INLINE {
            Self {
                entries: ClockEntries::Inline(Arc::from(entries.into_iter().collect::<Vec<_>>())),
            }
        } else {
            let mut wide = Sharded::default();
            for (chain, seq) in entries {
                wide.insert(chain, seq);
            }
            Self {
                entries: ClockEntries::Wide(wide),
            }
        }
    }

    /// The pointwise maximum of `heads`, plus `own` when the clock is a
    /// write's. A clock naming one head shares it: a read shares its entries,
    /// a write copies only the part its own dot falls in. Two or more heads
    /// start from the largest head's sharded parts and copy only the parts
    /// whose entries differ.
    pub(crate) fn join(heads: &[&DerivedClock], own: Option<(ChainRef, u64)>) -> Self {
        match (heads, own) {
            ([], None) => Self {
                entries: ClockEntries::default(),
            },
            ([head], None) => Self {
                entries: head.entries.clone(),
            },
            ([head], Some((chain, seq))) => match &head.entries {
                ClockEntries::Wide(entries) => {
                    let mut entries = entries.clone();
                    entries.insert(chain, seq);
                    Self {
                        entries: ClockEntries::Wide(entries),
                    }
                }
                ClockEntries::Inline(entries) => {
                    let mut merged: BTreeMap<ChainRef, u64> = entries.iter().copied().collect();
                    merged.insert(chain, seq);
                    Self::from_entries(merged)
                }
            },
            (heads, own) => {
                let largest = heads
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, head)| head.len())
                    .map(|(index, _)| index);
                if let Some(largest) = largest
                    && let ClockEntries::Wide(entries) = &heads[largest].entries
                {
                    let mut merged = entries.clone();
                    for (index, head) in heads.iter().enumerate() {
                        if index == largest {
                            continue;
                        }
                        for (chain, seq) in head.entries() {
                            if merged.get(&chain).is_none_or(|at| *at < seq) {
                                merged.insert(chain, seq);
                            }
                        }
                    }
                    if let Some((chain, seq)) = own
                        && merged.get(&chain).is_none_or(|at| *at < seq)
                    {
                        merged.insert(chain, seq);
                    }
                    return Self {
                        entries: ClockEntries::Wide(merged),
                    };
                }
                let mut merged = BTreeMap::new();
                for head in heads {
                    for (chain, seq) in head.entries() {
                        let entry = merged.entry(chain).or_insert(0);
                        *entry = (*entry).max(seq);
                    }
                }
                if let Some((chain, seq)) = own {
                    merged.insert(chain, seq);
                }
                Self::from_entries(merged)
            }
        }
    }

    /// The dot `chain` at or below `seq`, when the clock lists it.
    pub(crate) fn get(&self, chain: &ChainRef) -> Option<u64> {
        match &self.entries {
            ClockEntries::Inline(entries) => entries
                .binary_search_by(|(entry, _)| entry.cmp(chain))
                .ok()
                .map(|index| entries[index].1),
            ClockEntries::Wide(entries) => entries.get(chain).copied(),
        }
    }

    /// Every entry, ascending by chain.
    pub(crate) fn entries(&self) -> ClockEntriesIter<'_> {
        match &self.entries {
            ClockEntries::Inline(entries) => ClockEntriesIter::Inline(entries.iter()),
            ClockEntries::Wide(entries) => {
                ClockEntriesIter::Wide(Box::new(entries.iter().map(|(chain, seq)| (*chain, *seq))))
            }
        }
    }

    /// This clock's entry count.
    pub(crate) fn len(&self) -> usize {
        match &self.entries {
            ClockEntries::Inline(entries) => entries.len(),
            ClockEntries::Wide(entries) => entries.len(),
        }
    }

    /// Test-only: how many bytes this clock's own allocations hold, counting
    /// an inline slice or a wide part once however many clocks share it.
    #[cfg(test)]
    pub(crate) fn estimated_bytes(&self, seen: &mut std::collections::BTreeSet<usize>) -> usize {
        match &self.entries {
            ClockEntries::Inline(entries) => {
                let pointer = Arc::as_ptr(entries) as *const (ChainRef, u64) as usize;
                if seen.insert(pointer) {
                    std::mem::size_of_val(&**entries)
                } else {
                    0
                }
            }
            ClockEntries::Wide(entries) => entries.estimated_bytes(seen),
        }
    }

    /// Test-only: how many sharded parts this clock does not share with
    /// `other`.
    #[cfg(test)]
    pub(crate) fn differing_shards(&self, other: &Self) -> usize {
        match (&self.entries, &other.entries) {
            (ClockEntries::Wide(left), ClockEntries::Wide(right)) => left.differing_shards(right),
            _ => usize::MAX,
        }
    }
}

/// The entries of a [`DerivedClock`], ascending by chain.
pub(crate) enum ClockEntriesIter<'a> {
    Inline(std::slice::Iter<'a, (ChainRef, u64)>),
    Wide(Box<dyn Iterator<Item = (ChainRef, u64)> + 'a>),
}

impl Iterator for ClockEntriesIter<'_> {
    type Item = (ChainRef, u64);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Inline(entries) => entries.next().copied(),
            Self::Wide(entries) => entries.next(),
        }
    }
}

/// Every subject clock a present-to-be record writes or reads, derived from
/// the clocks of the heads it names (design note 25, W2): a write's is their
/// pointwise maximum plus its own dot, a read's their maximum. Each of
/// `supersedes` and `seen` must be held and must write the subject, else the
/// record is `InvalidSupersedes`; a write whose join already holds its own
/// chain at or past its sequence is `InvalidClock`. The checkpoint subject's
/// clock is its own dot alone. A head pruned to a stub contributes the write
/// clock its committed stub entry binds (P-SPACE-CHECKPOINTS SC4b).
pub(super) fn derive_clocks(
    graph: &Graph,
    node: NodeId,
    own: ChainRef,
) -> Result<BTreeMap<SubjectId, DerivedClock>, GovernanceRejectReason> {
    let record = &graph.nodes[node];
    let seq = record.seq();
    let mut clocks = BTreeMap::new();
    for write in record.header.writes.as_slice() {
        let subject = SubjectId::of(&write.subject);
        let clock = if is_checkpoint_subject(subject, record.channel()) {
            derive_checkpoint(graph, write.supersedes.as_slice(), subject, own, seq)?
        } else {
            derive_write(graph, write.supersedes.as_slice(), subject, own, seq)?
        };
        clocks.insert(subject, clock);
    }
    for read in record.header.reads.as_slice() {
        let subject = SubjectId::of(&read.subject);
        let clock = derive_read(graph, read.seen.as_slice(), subject)?;
        clocks.entry(subject).or_insert(clock);
    }
    Ok(clocks)
}

/// A checkpoint write's derived clock: its own dot alone. Its superseded
/// heads must still write the checkpoint subject, and the join must not hold
/// its own chain at or past `seq`.
fn derive_checkpoint(
    graph: &Graph,
    heads: &[RoomOperationId],
    subject: SubjectId,
    own: ChainRef,
    seq: u64,
) -> Result<DerivedClock, GovernanceRejectReason> {
    let joined = derive_join(graph, heads, subject)?;
    if joined.get(&own).is_some_and(|at| at >= seq) {
        return Err(GovernanceRejectReason::InvalidClock);
    }
    Ok(DerivedClock::join(&[], Some((own, seq))))
}

/// A write's derived clock: the join of its superseded heads plus its own
/// dot, refusing a join that already holds its chain at or past `seq`.
fn derive_write(
    graph: &Graph,
    heads: &[RoomOperationId],
    subject: SubjectId,
    own: ChainRef,
    seq: u64,
) -> Result<DerivedClock, GovernanceRejectReason> {
    let joined = derive_join(graph, heads, subject)?;
    if joined.get(&own).is_some_and(|at| at >= seq) {
        return Err(GovernanceRejectReason::InvalidClock);
    }
    Ok(DerivedClock::join(&[&joined], Some((own, seq))))
}

/// A read's derived clock: the join of its seen heads.
fn derive_read(
    graph: &Graph,
    heads: &[RoomOperationId],
    subject: SubjectId,
) -> Result<DerivedClock, GovernanceRejectReason> {
    derive_join(graph, heads, subject)
}

/// The pointwise maximum of `heads`' derived write clocks for `subject`. Each
/// head must write the subject: one that only reads it is `InvalidSupersedes`,
/// as a record that does not write it is. A head pruned to a stub contributes
/// the clock the stub kept of that write.
fn derive_join(
    graph: &Graph,
    heads: &[RoomOperationId],
    subject: SubjectId,
) -> Result<DerivedClock, GovernanceRejectReason> {
    let mut clocks: Vec<&DerivedClock> = Vec::with_capacity(heads.len());
    for head in heads {
        if let Some(stub) = graph.stubs.get(head) {
            let Some((_, clock)) = stub.writes.get(&subject) else {
                return Err(GovernanceRejectReason::InvalidSupersedes);
            };
            clocks.push(clock);
            continue;
        }
        let node = graph
            .get(*head)
            .ok_or(GovernanceRejectReason::InvalidSupersedes)?;
        let writes_subject = graph.nodes[node]
            .header
            .writes
            .as_slice()
            .iter()
            .any(|write| SubjectId::of(&write.subject) == subject);
        if !writes_subject {
            return Err(GovernanceRejectReason::InvalidSupersedes);
        }
        let clock =
            derived_clock(graph, node, subject).ok_or(GovernanceRejectReason::InvalidSupersedes)?;
        clocks.push(clock);
    }
    Ok(DerivedClock::join(&clocks, None))
}

/// A record's derived clock for a subject it writes or reads.
pub(super) fn derived_clock(
    graph: &Graph,
    node: NodeId,
    subject: SubjectId,
) -> Option<&DerivedClock> {
    graph.nodes[node].clocks.get(&subject)
}

/// Whether `node` had seen `other` (ADR 0055 design section 3.1.3): its
/// derived clock for `subject` holds `other`'s dot, and `other`'s does not
/// hold its own -- two records each holding the other's dot, as two forks of
/// one chain at one position do, are concurrent. A clock naming a stub has
/// joined the write clock the stub kept, so it lists every chain the pruned
/// head had seen.
pub(super) fn dominates(graph: &Graph, node: NodeId, subject: SubjectId, other: NodeId) -> bool {
    if node == other {
        return false;
    }
    if is_checkpoint_subject(subject, graph.nodes[node].channel()) {
        let record = &graph.nodes[node];
        let earlier = &graph.nodes[other];
        // A checkpoint's clock is its own dot alone, so its causal past is
        // the only answer. Only a record at a lower depth -- and sequence on
        // its own chain -- can be in it; the walk stops at that depth rather
        // than deriving and keeping a frontier per old checkpoint.
        if earlier.depth >= record.depth
            || (earlier.chain == record.chain && earlier.seq() >= record.seq())
        {
            return false;
        }
        #[cfg(test)]
        graph
            .causal_tests
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return graph.reaches(node, other);
    }
    #[cfg(test)]
    graph
        .causal_tests
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    holds_dot(graph, node, subject, other) && !holds_dot(graph, other, subject, node)
}

/// Whether `node`'s derived clock for `subject` holds `other`'s dot.
fn holds_dot(graph: &Graph, node: NodeId, subject: SubjectId, other: NodeId) -> bool {
    let Some(clock) = derived_clock(graph, node, subject) else {
        return false;
    };
    let other_record = &graph.nodes[other];
    let chain = graph.chains[other_record.chain].chain_ref;
    clock.get(&chain).is_some_and(|at| at >= other_record.seq())
}

/// A record's class in the conflict order (ADR 0055 design section 3.1.4): a
/// revocation beats a grant, which beats a neutral record.
pub(super) fn conflict_class(action: &DecodedRoomScopedControlAction) -> u8 {
    use DecodedRoomScopedControlAction as Action;
    match action {
        Action::Denial(_)
        | Action::RoleUnassigned(_)
        | Action::AdminRemoved(_)
        | Action::RoleDeleted(_)
        | Action::TargetInviteCancelled(_)
        | Action::ChannelAccessRevoked(_)
        | Action::MessageUnpinned(_)
        | Action::JoinLinkRevoked(_)
        | Action::SpaceSoundRemoved(_)
        | Action::SpaceArchived(_)
        | Action::ChannelArchived(_)
        | Action::CategoryArchived(_) => 2,
        Action::TargetInviteAccepted(_)
        | Action::ObservedUnban(_)
        | Action::TargetInviteCreated(_)
        | Action::RoleAssigned(_)
        | Action::AdminAppointed(_)
        | Action::ChannelAccessGranted(_)
        | Action::MessagePinned(_)
        | Action::MessageApproved(_)
        | Action::RoleDefined(_)
        | Action::RoleUpdated(_)
        | Action::OwnershipOffered(_)
        | Action::OwnershipAccepted(_)
        | Action::OwnershipOfferClosed(_)
        | Action::SpaceEveryonePermissionsSet(_)
        | Action::ChannelPermissionOverrideSet(_)
        | Action::CategoryPermissionOverrideSet(_)
        | Action::JoinLinkCreated(_) => 1,
        _ => 0,
    }
}

/// The subject a checkpoint writes in its scope (P-SPACE-CHECKPOINTS): the
/// Space's checkpoint field, or its channel's.
pub(super) fn checkpoint_subject(channel: Option<RoomChannelId>) -> SubjectKey {
    match channel {
        Some(channel_id) => SubjectKey::ChannelField {
            channel_id,
            field: ChannelField::Checkpoint,
        },
        None => SubjectKey::SpaceField(SpaceField::Checkpoint),
    }
}

/// Whether `subject` is the checkpoint subject of `channel`'s scope (the Space's for `None`).
pub(super) fn is_checkpoint_subject(subject: SubjectId, channel: Option<RoomChannelId>) -> bool {
    subject == SubjectId::of(&checkpoint_subject(channel))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chains(count: u8) -> BTreeMap<ChainRef, u64> {
        (0..count)
            .map(|first| {
                let mut bytes = [0_u8; 32];
                bytes[0] = first;
                (ChainRef::from_bytes(bytes), u64::from(first) + 1)
            })
            .collect()
    }

    /// A clock is its contents, whichever storage form happens to hold them.
    #[test]
    fn inline_and_wide_clocks_with_the_same_entries_are_equal() {
        let entries = chains(32);
        let wide = DerivedClock::from_entries(entries.clone());
        let inline = DerivedClock {
            entries: ClockEntries::Inline(Arc::from(entries.into_iter().collect::<Vec<_>>())),
        };
        assert_eq!(wide, inline);
        assert_eq!(inline, wide);
    }

    /// A wide clock's parts are counted once however many records share it.
    #[test]
    fn estimated_bytes_counts_a_shared_wide_clock_once() {
        let clock = DerivedClock::from_entries(chains(64));
        let mut seen = std::collections::BTreeSet::new();
        let first = clock.estimated_bytes(&mut seen);
        let second = clock.estimated_bytes(&mut seen);
        assert_eq!(
            second,
            super::super::sharded::SHARDS
                * std::mem::size_of::<Option<Arc<std::collections::BTreeMap<ChainRef, u64>>>>()
        );
        assert!(first > second);
    }
}
