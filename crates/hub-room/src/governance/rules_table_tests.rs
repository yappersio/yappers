//! What the governance rules say, written down: every kind of governance
//! record signed by every kind of author in one Space, and random histories
//! of every family. The table lies beside this file and holds the verdicts of
//! 0.0.2, and those of the one kind added since, `set-personal-sounds`; a
//! verdict that moves fails here until someone decided what happens to
//! existing Spaces. Each line also holds its kind's number and the start of
//! the id of the owner's record, a hash of every byte the owner signed: a
//! kind or field that changes its number or its form fails here too.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::OpaqueExtensions,
    ids::DeviceId,
    room_join_link::{RoomJoinLinkCreatedAction, RoomJoinLinkRevokedAction},
    room_moderation_controls::*,
    room_onboarding::{RoomOnboardingAcceptedAction, RoomOnboardingSetAction},
    room_permission_controls::*,
    room_scoped_control::*,
    room_scoped_operation::{RoomScopedOperationIdBody, RoomScopedOperationUnsigned},
    space_infrastructure::RoomSpaceInfrastructureSetAction,
};

/// The verdicts of the rules 0.0.2 shipped, and of the kind added since.
const TABLE: &str = include_str!("governance_verdicts.txt");

/// What to do when a verdict moved, for whoever reads the failure.
const DECIDE: &str = "\
A governance verdict changed. Devices that have not updated keep the old one, so in the same \
Space they would count other members, roles or messages than this build, and stored messages \
would be judged otherwise after the update. If only a kind's number or a record's id moved, a \
shipped kind reads or writes other bytes than before: stored records no longer mean what they did.

Decide, then update crates/hub-room/src/governance/governance_verdicts.txt:
- A Space may hold a record the change judges otherwise: keep the old verdict. Nothing lets \
devices of both builds agree on the new one yet.
- A new record kind: older builds store it without effect from any member, so it must never be \
refused from one. A missing right is no effect. Then add its lines.
- Nobody can hold data the change touches: update the lines, and say why in the commit.";

/// The authors of the table, by their device in [`table_cast`].
const AUTHORS: [(usize, &str); 9] = [
    (0, "owner"),
    (5, "admin"),
    (4, "moderator"),
    (2, "member"),
    (6, "held"),
    (7, "brought-by-held"),
    (8, "kicked"),
    (9, "stranger"),
    (10, "invited-stranger"),
];

/// Story steps that lie further apart than the allowed clock skew.
const APART: usize = 1_240_000;

/// An account the owner banned that never joined.
const BANNED: AccountId = AccountId::from_bytes([0xb1; 32]);

type Control = RoomScopedControlAction;
type Sample = (&'static str, Option<RoomChannelId>, Control);

fn table_cast() -> Vec<Author> {
    let mut cast = cast_with_fourth();
    for (seed, account) in [(31, 0xd1), (32, 0xd2), (33, 0xd3), (34, 0xd4), (35, 0xd5)] {
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap(),
            account: AccountId::from_bytes([account; 32]),
            manifest: ManifestId::from_bytes([account; 32]),
        });
    }
    cast
}

fn v() -> WireVersion {
    WireVersion::new()
}

fn ext() -> OpaqueExtensions {
    OpaqueExtensions::empty()
}

pub(super) fn invite_control(story: &mut SignedPermissionStory<'_>, target: AccountId) -> Control {
    let builder = &mut story.story.builder;
    Control::target_invite_created(&RoomTargetInviteAction {
        version: v(),
        target_account_id: target,
        invite_nonce: builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(builder.clock()).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

pub(super) fn accept_control(
    story: &SignedPermissionStory<'_>,
    author: usize,
    invite: RoomOperationId,
) -> Control {
    let signer = &story.story.builder.cast[author];
    let request = signer
        .key
        .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
            ext: Default::default(),
            version: v(),
            room_id: story.story.room(),
            invite_operation_id: invite,
            requester_account_id: signer.account,
            requester_device_id: signer.key.device_id(),
            requester_device_generation: signer.key.generation(),
            requester_manifest_id: signer.manifest,
            request_nonce: [0x2a; 32],
            requested_at_ms: story.story.builder.clock(),
        })
        .unwrap();
    Control::target_invite_accepted(&RoomTargetInviteAcceptanceAction {
        version: v(),
        invite_operation_id: invite,
        target_account_id: signer.account,
        request,
        ext: Default::default(),
    })
    .unwrap()
}

fn deny_control(
    kind: RoomScopedDenialKind,
    subject: AccountId,
    membership: Option<RoomOperationId>,
) -> Control {
    Control::denial(&RoomScopedDenialAction {
        version: v(),
        kind,
        subject_account_id: subject,
        grant_operation_id: membership,
        ext: Default::default(),
    })
    .unwrap()
}

pub(super) fn role_control(permissions: RoomPermissions) -> Control {
    Control::role_defined(&RoomRoleDefinedAction {
        version: v(),
        name: RoomChannelName::new("Role".to_owned()).unwrap(),
        permissions,
        color: None,
        badge: None,
        hoist: false,
        ext: Default::default(),
    })
    .unwrap()
}

pub(super) fn assign_control(
    role: RoomOperationId,
    subject: AccountId,
    membership: RoomOperationId,
) -> Control {
    Control::role_assigned(&RoomRoleAssignedAction {
        version: v(),
        role_id: role,
        subject_account_id: subject,
        subject_membership_operation_id: membership,
        ext: Default::default(),
    })
    .unwrap()
}

fn appoint_control(subject: AccountId, membership: RoomOperationId) -> Control {
    Control::admin_appointed(&RoomAdminAppointedAction {
        version: v(),
        subject_account_id: subject,
        subject_membership_operation_id: membership,
        ext: Default::default(),
    })
    .unwrap()
}

fn onboarding_control(applies_from_ms: u64, required_version: u32) -> Control {
    Control::onboarding_set(&RoomOnboardingSetAction {
        version: v(),
        enabled: true,
        required_version,
        applies_from_ms,
        welcome: BoundedString::new("Welcome".to_owned()).unwrap(),
        rules: BoundedVec::new(Vec::new()).unwrap(),
        questions: BoundedVec::new(Vec::new()).unwrap(),
        self_roles: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

fn thread_control() -> Control {
    Control::thread_created(&RoomThreadCreatedAction {
        version: v(),
        anchor: RoomOperationId::from_bytes([7; 32]),
        title: ThreadTitle::new("Thread".to_owned()).unwrap(),
        auto_archive: ThreadAutoArchive::DAY,
        tags: ThreadTags::default(),
        ext: Default::default(),
    })
    .unwrap()
}

fn sound_control() -> Control {
    Control::space_sound_added(&RoomSpaceSoundAddedAction {
        version: v(),
        name: sound_name("Horn"),
        emoji: None,
        clip: sound_clip(4),
        ext: Default::default(),
    })
    .unwrap()
}

fn pin_control(message: u8) -> Control {
    Control::message_pinned(&RoomMessagePinnedAction {
        version: v(),
        message_create_operation_id: RoomOperationId::from_bytes([message; 32]),
        ext: Default::default(),
    })
    .unwrap()
}

fn link_control(cast: &[Author]) -> Control {
    Control::join_link_created(&RoomJoinLinkCreatedAction {
        version: v(),
        link_key: cast[0].key.signing_key().public_key(),
        expires_at_ms: None,
        max_uses: None,
        requires_approval: false,
        ext: Default::default(),
    })
    .unwrap()
}

fn offer_control(subject: AccountId, membership: RoomOperationId) -> Control {
    Control::ownership_offered(&RoomOwnershipOfferedAction {
        version: v(),
        new_owner_account_id: subject,
        new_owner_membership_operation_id: membership,
        account_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
    .unwrap()
}

fn channel_control(channel: RoomChannelIdBody, channel_type: RoomChannelType) -> Control {
    Control::channel_created(&RoomChannelCreatedAction {
        version: v(),
        kind: RoomChannelCreatedKind::GENESIS,
        channel_type,
        channel,
        name: RoomChannelName::new("channel".to_owned()).unwrap(),
        icon: None,
        ext: Default::default(),
    })
    .unwrap()
}

fn grant_control(grantee: RoomChannelAccessGrantee) -> Control {
    Control::channel_access_granted(&RoomChannelAccessGrantedAction {
        version: v(),
        grantee,
        mode: RoomChannelAccessMode::READ_WRITE,
        history: RoomHistoryEntitlement::ALL_RETAINED,
        ext: Default::default(),
    })
    .unwrap()
}

/// The Space the table's records are signed in, and the records they name.
struct Space<'a> {
    signed: SignedPermissionStory<'a>,
    text: RoomChannelId,
    forum: RoomChannelId,
    app: RoomChannelId,
    category: hub_core::ids::RoomCategoryId,
    grant: RoomOperationId,
    role: RoomOperationId,
    assignment: RoomOperationId,
    appointment: RoomOperationId,
    open_invite: RoomOperationId,
    link: RoomOperationId,
    ban: RoomOperationId,
    kick: RoomOperationId,
    pin: RoomOperationId,
    thread: RoomOperationId,
    sound: RoomOperationId,
    offer: RoomOperationId,
    memberships: BTreeMap<usize, RoomOperationId>,
}

impl<'a> Space<'a> {
    fn new(cast: &'a [Author]) -> Self {
        let bits = plain_member_bits()
            .union(RoomPermissions::INVITE)
            .union(RoomPermissions::CREATE_THREADS);
        let mut signed = SignedPermissionStory::new(cast, 7_001, bits);
        let mut memberships = BTreeMap::new();
        for author in [2, 4, 5, 8] {
            memberships.insert(author, signed.join(author));
        }
        let (text, grant) = Self::channel(&mut signed, RoomChannelType::TEXT);
        let (forum, _) = Self::channel(&mut signed, RoomChannelType::FORUM);
        let (app, _) = Self::channel(&mut signed, RoomChannelType::APP);
        let category = signed.category();
        let moderating = [
            RoomPermissions::KICK,
            RoomPermissions::BAN,
            RoomPermissions::UNBAN,
            RoomPermissions::MODERATE_MEMBERS,
            RoomPermissions::MODERATE_MESSAGES,
            RoomPermissions::DELETE_OTHERS_MESSAGES,
            RoomPermissions::PIN_MESSAGES,
            RoomPermissions::MANAGE_CHANNELS,
            RoomPermissions::MANAGE_THREADS,
        ]
        .into_iter()
        .fold(RoomPermissions::NONE, RoomPermissions::union);
        let role = signed.control(0, None, role_control(moderating));
        let assignment = signed.control(0, None, assign_control(role, THIRD, memberships[&4]));
        let appointment = signed.control(0, None, appoint_control(FOURTH, memberships[&5]));
        let banned = deny_control(RoomScopedDenialKind::ACCOUNT_BANNED, BANNED, None);
        let ban = signed.control(0, None, banned);
        let kicked = deny_control(
            RoomScopedDenialKind::GRANT_REVOKED,
            cast[8].account,
            Some(memberships[&8]),
        );
        let kick = signed.control(0, None, kicked);
        let pin = signed.control(0, Some(text), pin_control(0x51));
        let thread = signed.control(0, Some(text), thread_control());
        let sound = signed.control(0, None, sound_control());
        let link = signed.control(0, None, link_control(cast));
        // Whoever joins from here on is held until it accepts.
        signed.story.builder.step += APART;
        let from = signed.story.builder.clock();
        signed.control(0, None, onboarding_control(from, 1));
        memberships.insert(6, signed.join(6));
        // The held member's invite, and who joined through it.
        let control = invite_control(&mut signed, cast[7].account);
        let invite = signed.control(6, None, control);
        let control = accept_control(&signed, 7, invite);
        memberships.insert(7, signed.control(7, None, control));
        let control = invite_control(&mut signed, cast[10].account);
        let open_invite = signed.control(0, None, control);
        let offer = signed.control(0, None, offer_control(MEMBER, memberships[&2]));
        signed.story.builder.step += APART;
        Self {
            signed,
            text,
            forum,
            app,
            category,
            grant,
            role,
            assignment,
            appointment,
            open_invite,
            link,
            ban,
            kick,
            pin,
            thread,
            sound,
            offer,
            memberships,
        }
    }

    /// A channel of `channel_type` every member reads and writes, and the
    /// grant that says so.
    fn channel(
        signed: &mut SignedPermissionStory<'_>,
        channel_type: RoomChannelType,
    ) -> (RoomChannelId, RoomOperationId) {
        let body = RoomChannelIdBody {
            version: v(),
            room_id: signed.story.room(),
            nonce: signed.story.builder.nonce(),
        };
        let id = derive_room_channel_id(&body).unwrap();
        signed.control(0, Some(id), channel_control(body, channel_type));
        let everyone = grant_control(RoomChannelAccessGrantee::Everyone);
        let grant = signed.control(0, Some(id), everyone);
        (id, grant)
    }

    /// One record of every kind as `author` would sign it, by name: the
    /// channel it is signed in, if any, and its action. Several where a kind
    /// means several things.
    fn samples(&mut self, author: usize) -> Vec<Sample> {
        let mut samples = self.membership_samples(author);
        samples.extend(self.role_samples());
        samples.extend(self.space_samples(author));
        samples.extend(self.channel_samples(author));
        samples.extend(self.moderation_samples(author));
        samples
    }

    fn membership_samples(&mut self, author: usize) -> Vec<Sample> {
        let cast = self.signed.story.builder.cast;
        let member = self.memberships[&2];
        let own = self.memberships.get(&author).copied().unwrap_or(member);
        let invite = invite_control(&mut self.signed, AccountId::from_bytes([0xe1; 32]));
        let kick = RoomScopedDenialKind::GRANT_REVOKED;
        let ban = RoomScopedDenialKind::ACCOUNT_BANNED;
        let leave = RoomScopedDenialKind::MEMBER_LEFT;
        let unban = Control::observed_unban(&RoomObservedUnbanAction {
            version: v(),
            subject_account_id: BANNED,
            observed_ban_ids: BoundedVec::new(vec![self.ban]).unwrap(),
            ext: ext(),
        });
        let cancel = Control::target_invite_cancelled(&RoomTargetInviteCancellationAction {
            version: v(),
            invite_operation_id: self.open_invite,
            ext: ext(),
        });
        let revoke = Control::join_link_revoked(&RoomJoinLinkRevokedAction {
            version: v(),
            link_operation_id: self.link,
            ext: ext(),
        });
        let onboarded = Control::onboarding_accepted(&RoomOnboardingAcceptedAction {
            version: v(),
            membership_operation_id: own,
            accepted_version: 1,
            ext: ext(),
        });
        let accept = accept_control(&self.signed, author, self.open_invite);
        vec![
            ("kick", None, deny_control(kick, MEMBER, Some(member))),
            ("ban", None, deny_control(ban, MEMBER, None)),
            ("ban-admin", None, deny_control(ban, FOURTH, None)),
            (
                "leave",
                None,
                deny_control(leave, cast[author].account, Some(own)),
            ),
            ("unban", None, unban.unwrap()),
            ("invite", None, invite),
            ("accept-invite", None, accept),
            ("cancel-invite", None, cancel.unwrap()),
            ("create-link", None, link_control(cast)),
            ("revoke-link", None, revoke.unwrap()),
            ("set-onboarding", None, onboarding_control(0, 2)),
            ("accept-onboarding", None, onboarded.unwrap()),
        ]
    }

    fn role_samples(&self) -> Vec<Sample> {
        let member = self.memberships[&2];
        let send = RoomPermissions::SEND_MESSAGE;
        let update = Control::role_updated(&RoomRoleUpdatedAction {
            version: v(),
            role_id: self.role,
            name: RoomChannelName::new("Renamed".to_owned()).unwrap(),
            permissions: send,
            color: None,
            badge: None,
            hoist: false,
            ext: ext(),
        });
        let delete = Control::role_deleted(&RoomRoleDeletedAction {
            version: v(),
            role_id: self.role,
            ext: ext(),
        });
        let unassign = Control::role_unassigned(&RoomRoleUnassignedAction {
            version: v(),
            assignment_operation_id: self.assignment,
            ext: ext(),
        });
        let remove = Control::admin_removed(&RoomAdminRemovedAction {
            version: v(),
            appointment_operation_id: self.appointment,
            ext: ext(),
        });
        let everyone =
            Control::space_everyone_permissions_set(&RoomSpaceEveryonePermissionsSetAction {
                version: v(),
                permissions: send,
                ext: ext(),
            });
        let channel =
            Control::channel_permission_override_set(&RoomChannelPermissionOverrideSetAction {
                version: v(),
                target: RoomPermissionOverrideTarget::Everyone,
                allow: RoomPermissions::NONE,
                deny: RoomPermissions::ADD_REACTIONS,
                ext: ext(),
            });
        let category =
            Control::category_permission_override_set(&RoomCategoryPermissionOverrideSetAction {
                version: v(),
                category_id: self.category,
                target: RoomPermissionOverrideTarget::Everyone,
                allow: RoomPermissions::NONE,
                deny: RoomPermissions::ADD_REACTIONS,
                ext: ext(),
            });
        let sync = Control::channel_permission_sync_set(&RoomChannelPermissionSyncSetAction {
            version: v(),
            category_id: None,
            ext: ext(),
        });
        let revoke = Control::channel_access_revoked(&RoomChannelAccessRevokedAction {
            version: v(),
            grant_operation_id: self.grant,
            ext: ext(),
        });
        let text = Some(self.text);
        vec![
            ("define-role", None, role_control(send)),
            ("update-role", None, update.unwrap()),
            ("delete-role", None, delete.unwrap()),
            (
                "assign-role",
                None,
                assign_control(self.role, MEMBER, member),
            ),
            ("unassign-role", None, unassign.unwrap()),
            ("appoint-admin", None, appoint_control(MEMBER, member)),
            ("remove-admin", None, remove.unwrap()),
            ("set-everyone", None, everyone.unwrap()),
            ("override-channel", text, channel.unwrap()),
            ("override-category", None, category.unwrap()),
            ("sync-permissions", text, sync.unwrap()),
            (
                "grant-access",
                text,
                grant_control(RoomChannelAccessGrantee::Role { role_id: self.role }),
            ),
            ("revoke-access", text, revoke.unwrap()),
        ]
    }

    fn space_samples(&self, author: usize) -> Vec<Sample> {
        let signer = &self.signed.story.builder.cast[author];
        let member = self.memberships[&2];
        let unsigned = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
        let create = Control::space_created(&RoomSpaceCreatedAction {
            version: v(),
            kind: RoomSpaceCreatedKind::GENESIS,
            genesis: RoomScopedGenesisIdBody {
                version: v(),
                space_kind: SpaceKind::SPACE,
                group_channels: None,
                creator_account_id: signer.account,
                creator_device_id: signer.key.device_id(),
                creator_device_generation: signer.key.generation(),
                nonce: [0xc0; 32],
            },
            name: RoomName::new("Another".to_owned()).unwrap(),
            default_member_permissions: plain_member_bits(),
            ext: Default::default(),
        });
        let update = Control::space_updated(&RoomSpaceUpdatedAction {
            version: v(),
            name: Some(RoomName::new("Renamed".to_owned()).unwrap()),
            description: None,
            ext: Default::default(),
        });
        let archive = Control::space_archived(&RoomSpaceArchivedAction {
            version: v(),
            ext: ext(),
        });
        let avatar = Control::space_avatar_set(&RoomSpaceAvatarSetAction {
            version: v(),
            avatar: None,
            ext: ext(),
        });
        let policy = Control::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
            version: v(),
            policy: RoomScopedJoinPolicy::OPEN,
            ext: ext(),
        });
        let relays = Control::space_infrastructure_set(&RoomSpaceInfrastructureSetAction {
            version: v(),
            relays: BoundedVec::new(Vec::new()).unwrap(),
            ext: ext(),
        });
        let history = Control::space_history_policy_set(&RoomSpaceHistoryPolicySetAction {
            version: v(),
            history: RoomHistoryEntitlement::ALL_RETAINED,
            ext: ext(),
        });
        let accept = Control::ownership_accepted(&RoomOwnershipAcceptedAction {
            version: v(),
            offer_operation_id: self.offer,
            account_signature: unsigned,
            ext: ext(),
        });
        let close = Control::ownership_offer_closed(&RoomOwnershipOfferClosedAction {
            version: v(),
            offer_operation_id: self.offer,
            account_signature: unsigned,
            ext: ext(),
        });
        let checkpoint = Control::governance_checkpoint(&RoomGovernanceCheckpointAction {
            version: v(),
            rules: GOVERNANCE_RULES_VERSION,
            previous: None,
            covered_chains: 1,
            covered_root: [1; 32],
            state_rows: 1,
            state_root: [2; 32],
            stub_count: 0,
            stub_root: [3; 32],
            ext: ext(),
        });
        let fix = Control::device_past_fixed(&RoomDevicePastFixedAction {
            version: v(),
            subject_account_id: signer.account,
            device_id: DeviceId::from_bytes([9; 32]),
            device_generation: 1,
            tops: BoundedVec::new(Vec::new()).unwrap(),
            ext: ext(),
        });
        let bucket = Control::creation_bucket_opened(&RoomCreationBucketOpenedAction {
            version: v(),
            ext: ext(),
        });
        let rename = Control::space_sound_updated(&RoomSpaceSoundUpdatedAction {
            version: v(),
            sound_id: self.sound,
            name: sound_name("Bell"),
            emoji: None,
            ext: ext(),
        });
        let remove = Control::space_sound_removed(&RoomSpaceSoundRemovedAction {
            version: v(),
            sound_id: self.sound,
            ext: ext(),
        });
        let personal = Control::space_personal_sounds_set(&SpacePersonalSoundsSet {
            version: v(),
            allowed: false,
            ext: ext(),
        });
        vec![
            ("create-space", None, create.unwrap()),
            ("update-space", None, update.unwrap()),
            ("archive-space", None, archive.unwrap()),
            ("set-avatar", None, avatar.unwrap()),
            ("set-join-policy", None, policy.unwrap()),
            ("set-infrastructure", None, relays.unwrap()),
            ("set-history-policy", None, history.unwrap()),
            ("offer-ownership", None, offer_control(MEMBER, member)),
            ("accept-ownership", None, accept.unwrap()),
            ("close-ownership-offer", None, close.unwrap()),
            ("checkpoint", None, checkpoint.unwrap()),
            ("fix-device-past", None, fix.unwrap()),
            ("open-creation-bucket", None, bucket.unwrap()),
            ("add-sound", None, sound_control()),
            ("update-sound", None, rename.unwrap()),
            ("remove-sound", None, remove.unwrap()),
            ("set-personal-sounds", None, personal.unwrap()),
        ]
    }

    fn channel_samples(&self, author: usize) -> Vec<Sample> {
        let signer = &self.signed.story.builder.cast[author];
        let room_id = self.signed.story.room();
        let nonce = [0xc0 + u8::try_from(author).unwrap(); 32];
        let order = hub_core::fractional_index::OrderKey::first;
        let name = |name: &str| RoomChannelName::new(name.to_owned()).unwrap();
        let new_channel = RoomChannelIdBody {
            version: v(),
            room_id,
            nonce,
        };
        let epoch = Control::channel_key_epoch(&ChannelKeyEpochAnnouncementAction {
            version: v(),
            epoch: ChannelKeyEpochIdBody {
                version: v(),
                room_id,
                channel_id: self.text,
                epoch: 1,
                issuer_account_id: signer.account,
                issuer_device_id: signer.key.device_id(),
                issuer_device_generation: signer.key.generation(),
                nonce,
                previous_epoch_id: None,
                key_commitment: [7; 32],
            },
            reason: ChannelKeyEpochReasonKind::INITIAL,
            ext: Default::default(),
        });
        let create = Control::category_created(&RoomCategoryCreatedAction {
            version: v(),
            kind: RoomCategoryCreatedKind::GENESIS,
            category: hub_core::room_category::RoomCategoryIdBody {
                version: v(),
                room_id,
                nonce,
            },
            name: name("Category"),
            order_key: order(),
            ext: ext(),
        });
        let update = Control::category_updated(&RoomCategoryUpdatedAction {
            version: v(),
            category_id: self.category,
            name: Some(name("Renamed")),
            order_key: None,
            ext: ext(),
        });
        let archive = Control::category_archived(&RoomCategoryArchivedAction {
            version: v(),
            category_id: self.category,
            ext: ext(),
        });
        let place = Control::channel_placement_set(&RoomChannelPlacementSetAction {
            version: v(),
            category_id: Some(self.category),
            order_key: order(),
            ext: ext(),
        });
        let rename = Control::channel_updated(&RoomChannelUpdatedAction {
            version: v(),
            name: Some(name("Renamed")),
            topic: None,
            icon: None,
            ext: Default::default(),
        });
        let delete = Control::channel_archived(&RoomChannelArchivedAction {
            version: v(),
            ext: ext(),
        });
        let unpin = Control::message_unpinned(&RoomMessageUnpinnedAction {
            version: v(),
            pin_operation_id: self.pin,
            ext: ext(),
        });
        let app = Control::channel_app_set(&app_pin(6, 1, 1_000));
        let lock = Control::thread_updated(&RoomThreadUpdatedAction {
            version: v(),
            thread_id: self.thread,
            title: None,
            archived: None,
            locked: Some(true),
            hidden: None,
            auto_archive: None,
            tags: None,
            ext: ext(),
        });
        let tags = Control::forum_tags_set(&RoomForumTagsSetAction {
            version: v(),
            tags: Default::default(),
            require_tag: false,
            ext: ext(),
        });
        let text = Some(self.text);
        vec![
            (
                "create-channel",
                Some(derive_room_channel_id(&new_channel).unwrap()),
                channel_control(new_channel, RoomChannelType::TEXT),
            ),
            ("announce-epoch", text, epoch.unwrap()),
            ("create-category", None, create.unwrap()),
            ("update-category", None, update.unwrap()),
            ("archive-category", None, archive.unwrap()),
            ("place-channel", text, place.unwrap()),
            ("update-channel", text, rename.unwrap()),
            ("archive-channel", text, delete.unwrap()),
            ("pin", text, pin_control(0x52)),
            ("unpin", text, unpin.unwrap()),
            ("pin-app", Some(self.app), app.unwrap()),
            ("create-thread", text, thread_control()),
            ("lock-thread", text, lock.unwrap()),
            ("set-forum-tags", Some(self.forum), tags.unwrap()),
        ]
    }

    fn moderation_samples(&self, _author: usize) -> Vec<Sample> {
        let now = self.signed.story.builder.clock();
        let filter = Control::word_filter_set(&RoomWordFilterSetAction {
            version: v(),
            presets: BoundedVec::new(Vec::new()).unwrap(),
            hold_days: 1,
            ext: ext(),
        });
        let page = Control::word_filter_entries_set(&RoomWordFilterEntriesSetAction {
            version: v(),
            page: 0,
            entries: BoundedVec::new(Vec::new()).unwrap(),
            ext: ext(),
        });
        let automod = Control::automod_set(&RoomAutoModSetAction {
            version: v(),
            link_mode: RoomAutoModLinkMode::OFF,
            link_action: RoomAutoModAction::HOLD,
            link_exempt_role: None,
            mention_limit: 0,
            mention_action: RoomAutoModAction::HOLD,
            repeat_count: 0,
            repeat_window_seconds: 10,
            rate_count: 0,
            exempt_roles: BoundedVec::new(Vec::new()).unwrap(),
            ext: ext(),
        });
        let domains = Control::automod_link_domains_set(&RoomAutoModLinkDomainsSetAction {
            version: v(),
            page: 0,
            domains: BoundedVec::new(Vec::new()).unwrap(),
            ext: ext(),
        });
        let approve = Control::message_approved(&RoomMessageApprovedAction {
            version: v(),
            revision_operation_id: RoomOperationId::from_bytes([0x53; 32]),
            ext: ext(),
        });
        let purge = Control::member_purged(&RoomMemberPurgedAction {
            version: v(),
            subject_account_id: MEMBER,
            since_ms: 0,
            ext: ext(),
        });
        let prune = Control::content_pruned(&RoomContentPrunedAction {
            version: v(),
            before_ms: now,
            kept: BoundedVec::new(Vec::new()).unwrap(),
            ext: ext(),
        });
        let slow = Control::channel_slow_mode_set(&RoomChannelSlowModeSetAction {
            version: v(),
            seconds: 10,
            ext: ext(),
        });
        let wait = Control::new_member_wait_set(&RoomNewMemberWaitSetAction {
            version: v(),
            minutes: 10,
            ext: ext(),
        });
        let time_out = Control::member_timed_out(&RoomMemberTimedOutAction {
            version: v(),
            subject_account_id: MEMBER,
            until_ms: now + 60_000,
            ext: ext(),
        });
        let guard = Control::space_join_guard_set(&RoomSpaceJoinGuardSetAction {
            version: v(),
            lockdown: true,
            max_joins: 0,
            per_minutes: 0,
            invite_generation: 1,
            ext: ext(),
        });
        let void = Control::loss_voided(&RoomLossVoidedAction {
            version: v(),
            loss_operation_id: self.kick,
            ext: ext(),
        });
        let text = Some(self.text);
        vec![
            ("set-word-filter", None, filter.unwrap()),
            ("set-word-filter-page", None, page.unwrap()),
            ("set-automod", None, automod.unwrap()),
            ("set-automod-domains", None, domains.unwrap()),
            ("approve-message", text, approve.unwrap()),
            ("purge-member", None, purge.unwrap()),
            ("prune-channel", text, prune.unwrap()),
            ("set-slow-mode", text, slow.unwrap()),
            ("set-new-member-wait", None, wait.unwrap()),
            ("time-out", None, time_out.unwrap()),
            ("set-join-guard", None, guard.unwrap()),
            ("void-loss", None, void.unwrap()),
        ]
    }

    /// The id and verdict of `control` as `author`'s next record, signed over
    /// everything the Space holds, or why it never got one; the Space is then
    /// as it was. An author whose membership does not count here names it all
    /// the same, as its own device does until it hears.
    fn probe(
        &mut self,
        author: usize,
        channel: Option<RoomChannelId>,
        control: Control,
    ) -> Result<(RoomOperationId, String), String> {
        let action = control.decode().unwrap();
        let creation = matches!(action, Action::ChannelCreated(_));
        let control = if channel.is_some() {
            control.anchored(self.signed.space_heads_anchor())
        } else {
            control
        };
        let story = &mut self.signed.story;
        let mut draft = match channel {
            Some(channel) => story.builder.channel_draft(channel, &control),
            None => story.builder.space_draft(&control),
        };
        if creation {
            draft.authority = super::super::space_authority(story.room());
        }
        let signer = &story.builder.cast[author];
        let (author_seq, previous) = story.next(author, &draft.scope);
        let header = self.signed.evaluator.draft_header(&crate::GovernanceDraft {
            scope: draft.scope,
            author_account_id: signer.account,
            author_device_id: signer.key.device_id(),
            author_device_generation: signer.key.generation(),
            author_seq,
            action: &action,
        });
        let mut header = match header {
            Ok(header) => header,
            Err(error) => return Err(format!("undrafted:{error:?}")),
        };
        let counts = self.signed.evaluator.membership(signer.account).is_some();
        if !counts && let Some(membership) = self.memberships.get(&author) {
            header.authority = BoundedVec::new(vec![*membership]).unwrap();
        }
        let mut heads = BTreeMap::new();
        for operation in story.history() {
            let body = &operation.unsigned.id_body;
            if body.scope == draft.scope {
                heads.insert(body.author_device_id, operation.unsigned.operation_id);
            }
        }
        // The owner's head holds nearly all; the newest of the rest do too.
        let mut parents: Vec<RoomOperationId> = heads
            .into_values()
            .filter(|head| Some(*head) != previous)
            .take(8)
            .collect();
        parents.sort_unstable();
        let record = hub_core::room_scoped_governance::GovernanceRecord {
            header,
            action: control,
        };
        let id_body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: v(),
            scope: draft.scope,
            author_account_id: signer.account,
            author_device_id: signer.key.device_id(),
            author_device_generation: signer.key.generation(),
            author_manifest_id: signer.manifest,
            author_seq,
            previous_operation_id: previous,
            causal_parents: BoundedVec::new(parents).unwrap(),
            authority: draft.authority,
            created_at_ms: story.builder.clock(),
            operation_kind: draft.kind,
            operation_body: BoundedBytes::new(encode_canonical_body(&record).unwrap()).unwrap(),
        };
        let operation = signer
            .key
            .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: v(),
                operation_id: derive_room_scoped_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap();
        let id = operation.unsigned.operation_id;
        let input = match GovernanceInput::from_operation(Arc::new(operation)) {
            Ok(input) => input,
            Err(error) => return Err(format!("unreadable:{error:?}")),
        };
        let evaluator = &mut self.signed.evaluator;
        let report = evaluator.insert(vec![input]);
        let label = match report.refused.first() {
            Some((_, refusal)) => Err(format!("not-taken:{refusal:?}")),
            None => Ok((id, verdict_label(&verdict(evaluator, id)))),
        };
        evaluator.remove(&[id]);
        label
    }
}

/// The table as this build's rules give it: a line per kind of record naming
/// each verdict and the authors who get it, then a line per family of random
/// histories with the digest of every record's verdict.
fn table() -> String {
    let cast = table_cast();
    let mut space = Space::new(&cast);
    let names: Vec<&'static str> = space.samples(0).iter().map(|sample| sample.0).collect();
    let mut covered = BTreeSet::new();
    let mut records = vec![String::new(); names.len()];
    let mut rows: Vec<Vec<(String, Vec<&str>)>> = vec![Vec::new(); names.len()];
    for (author, author_name) in AUTHORS {
        for (index, (_, channel, control)) in space.samples(author).into_iter().enumerate() {
            let code = control.kind.code();
            let label = match space.probe(author, channel, control) {
                Ok((id, label)) => {
                    covered.insert(code);
                    if author_name == "owner" {
                        let start: String = id.as_bytes()[..8]
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect();
                        records[index] = format!("kind {code}, record {start}");
                    }
                    label
                }
                Err(unjudged) => unjudged,
            };
            let row = &mut rows[index];
            match row.iter_mut().find(|(known, _)| *known == label) {
                Some((_, authors)) => authors.push(author_name),
                None => row.push((label, vec![author_name])),
            }
        }
    }
    let known: BTreeSet<u16> = (0..=u16::MAX)
        .filter(|code| RoomScopedControlKind::from_code(*code).is_ok())
        .collect();
    assert_eq!(
        covered, known,
        "every kind this build knows needs a sample in `Space::samples` that gets a verdict"
    );
    let mut text = String::new();
    for ((name, record), row) in names.iter().zip(records).zip(rows) {
        let verdicts: Vec<String> = row
            .into_iter()
            .map(|(label, authors)| format!("{label} = {}", authors.join(" ")))
            .collect();
        text.push_str(&format!("{name} ({record}): {}\n", verdicts.join("; ")));
    }
    let cast = super::cast();
    for (family, seeds, denials, roles, devices, transfers) in families() {
        let mut hasher = blake3::Hasher::new();
        for seed in 1..=seeds.min(12) {
            let (room, history) =
                random_mixed_history(&cast, seed, denials, roles, devices, transfers, true);
            let state = reduce_scoped_space(room, &history).unwrap();
            let inputs = derive(&history, &state).inputs;
            hasher.update(label_verdict_fingerprint(&inputs).as_bytes());
        }
        text.push_str(&format!(
            "random {family}: {}\n",
            hasher.finalize().to_hex()
        ));
    }
    text
}

/// A verdict changes only by a decision ([`DECIDE`]).
#[test]
fn a_verdict_change_needs_a_decision() {
    let now = table();
    let (was, is): (Vec<&str>, Vec<&str>) = (TABLE.lines().collect(), now.lines().collect());
    if was == is {
        return;
    }
    let gone = was.iter().filter(|line| !is.contains(line));
    let new = is.iter().filter(|line| !was.contains(line));
    let moved: Vec<String> = gone
        .map(|line| format!("- {line}"))
        .chain(new.map(|line| format!("+ {line}")))
        .collect();
    panic!("{DECIDE}\n\n{}\n", moved.join("\n"));
}
