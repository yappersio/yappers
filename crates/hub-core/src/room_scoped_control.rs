//! Access, invitation and denial controls carried by scoped signed operations.
//! These checks bind canonical shape and partition, not effective authority.

pub use crate::space_infrastructure::RoomSpaceInfrastructureSetAction;

use crate::codec::canonical_body;
pub use crate::room_app_controls::{AppMode, RoomChannelAppSetAction};
pub use crate::room_join_link::{RoomJoinLinkCreatedAction, RoomJoinLinkRevokedAction};
pub use crate::room_moderation_controls::{
    RoomChannelSlowModeSetAction, RoomContentPrunedAction, RoomMemberPurgedAction,
    RoomMemberTimedOutAction, RoomNewMemberWaitSetAction, RoomSpaceJoinGuardSetAction,
};
pub use crate::room_onboarding::{RoomOnboardingAcceptedAction, RoomOnboardingSetAction};
pub use crate::room_permission_controls::{
    RoomCategoryPermissionOverrideSetAction, RoomChannelPermissionOverrideSetAction,
    RoomChannelPermissionSyncSetAction, RoomPermissionOverrideTarget,
    RoomSpaceEveryonePermissionsSetAction,
};
use crate::wire::open_u16_registry;
use std::fmt;

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        UnknownPart, decode_canonical_body, encode_canonical_body, extensions, private,
    },
    content::{CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES, content_chunk_count},
    domains::IdentifierDomain,
    fractional_index::OrderKey,
    ids::{
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, DeviceId, RoomCategoryId, RoomChannelId,
        RoomId, RoomOperationId, RoomScopeId,
    },
    limits::{
        CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES, CHANNEL_KEY_EPOCH_EXTENSION_BYTES,
        MAX_KEY_BUNDLE_CHUNKS, ROOM_ADMIN_APPOINTED_ACTION_BYTES, ROOM_ADMIN_REMOVED_ACTION_BYTES,
        ROOM_AUTOMOD_DOMAIN_BYTES, ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES, ROOM_AUTOMOD_DOMAIN_PAGES,
        ROOM_AUTOMOD_EXEMPT_ROLES, ROOM_AUTOMOD_LINK_DOMAINS_SET_ACTION_BYTES,
        ROOM_AUTOMOD_MAX_MENTIONS, ROOM_AUTOMOD_MAX_RATE_COUNT, ROOM_AUTOMOD_MAX_REPEAT_COUNT,
        ROOM_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS, ROOM_AUTOMOD_SET_ACTION_BYTES,
        ROOM_CATEGORY_ARCHIVED_ACTION_BYTES, ROOM_CATEGORY_CREATED_ACTION_BYTES,
        ROOM_CATEGORY_UPDATED_ACTION_BYTES, ROOM_CHANNEL_ACCESS_GRANTED_ACTION_BYTES,
        ROOM_CHANNEL_ACCESS_REVOKED_ACTION_BYTES, ROOM_CHANNEL_ARCHIVED_ACTION_BYTES,
        ROOM_CHANNEL_CREATED_ACTION_BYTES, ROOM_CHANNEL_PLACEMENT_SET_ACTION_BYTES,
        ROOM_CHANNEL_UPDATED_ACTION_BYTES, ROOM_COVER_FOCAL_MAX,
        ROOM_CREATION_BUCKET_OPENED_ACTION_BYTES, ROOM_DEVICE_PAST_FIXED_ACTION_BYTES,
        ROOM_DEVICE_PAST_TOPS, ROOM_FORUM_TAGS_SET_ACTION_BYTES,
        ROOM_GOVERNANCE_CHECKPOINT_ACTION_BYTES, ROOM_ICON_ID_BYTES, ROOM_LOSS_VOIDED_ACTION_BYTES,
        ROOM_MESSAGE_APPROVED_ACTION_BYTES, ROOM_MESSAGE_PINNED_ACTION_BYTES,
        ROOM_MESSAGE_UNPINNED_ACTION_BYTES, ROOM_OBSERVED_UNBAN_ACTION_BYTES,
        ROOM_OWNERSHIP_ACCEPTED_ACTION_BYTES, ROOM_OWNERSHIP_OFFER_CLOSED_ACTION_BYTES,
        ROOM_OWNERSHIP_OFFERED_ACTION_BYTES, ROOM_ROLE_ASSIGNED_ACTION_BYTES,
        ROOM_ROLE_DEFINED_ACTION_BYTES, ROOM_ROLE_DELETED_ACTION_BYTES,
        ROOM_ROLE_UNASSIGNED_ACTION_BYTES, ROOM_ROLE_UPDATED_ACTION_BYTES,
        ROOM_SCOPED_CONTROL_ACTION_BYTES, ROOM_SCOPED_CONTROL_BODY_BYTES,
        ROOM_SCOPED_CONTROL_EXTENSION_BYTES, ROOM_SCOPED_DENIAL_ACTION_BYTES,
        ROOM_SCOPED_GENESIS_ID_BODY_BYTES, ROOM_SCOPED_OBSERVED_BANS,
        ROOM_SPACE_ARCHIVED_ACTION_BYTES, ROOM_SPACE_AVATAR_SET_ACTION_BYTES,
        ROOM_SPACE_CREATED_ACTION_BYTES, ROOM_SPACE_HISTORY_POLICY_SET_ACTION_BYTES,
        ROOM_SPACE_JOIN_POLICY_SET_ACTION_BYTES, ROOM_SPACE_SOUND_ADDED_ACTION_BYTES,
        ROOM_SPACE_SOUND_REMOVED_ACTION_BYTES, ROOM_SPACE_SOUND_UPDATED_ACTION_BYTES,
        ROOM_SPACE_UPDATED_ACTION_BYTES, ROOM_TARGET_INVITE_ACCEPTANCE_BODY_BYTES,
        ROOM_TARGET_INVITE_BODY_BYTES, ROOM_TARGET_INVITE_CANCELLATION_BODY_BYTES,
        ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS, ROOM_THREAD_CREATED_ACTION_BYTES,
        ROOM_THREAD_UPDATED_ACTION_BYTES, ROOM_WORD_FILTER_ENTRIES_SET_ACTION_BYTES,
        ROOM_WORD_FILTER_ENTRY_BYTES, ROOM_WORD_FILTER_PAGE_ENTRIES, ROOM_WORD_FILTER_PAGES,
        ROOM_WORD_FILTER_PRESETS, ROOM_WORD_FILTER_SET_ACTION_BYTES, SMALL_EXTENSION_BYTES,
        SPACE_PERSONAL_SOUNDS_SET_ACTION_BYTES, SPACE_TITLE_RECORD_SIGNED_BYTES,
    },
    room::RoomName,
    room_category::RoomCategoryIdBody,
    room_channel::{RoomChannelName, RoomChannelTopic},
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_metadata::{RoomAvatarContentRef, RoomImageBounds, RoomMetadataShapeError},
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::RoomScopeKind,
    room_scoped_governance::UnknownGovernancePart,
    room_scoped_operation::{RoomScopedAnchor, RoomScopedGrantKind, SignedRoomScopedOperation},
    room_target_join::SignedRoomTargetJoinRequest,
    wire::{ChannelKeyHistoryLink, WireVersion},
};

// P-FORWARD-COMPAT D3: every kind and value code here is open. Any code but a reserved one
// decodes, and the shape check of a body naming one this build does not know reports
// `UnknownKind`, which the codec turns into `CanonicalWireError::Unknown`: never a malformed body.
// A reserved code is a retired kind: it never decodes (fail closed), `from_code` refuses it as
// `ReservedKind`, and no constant may take it again (checked when the crate compiles).
macro_rules! open_kind {
    ($name:ident, $($variant:ident = $code:literal),+ $(,)?) => {
        open_kind!($name, reserved [], $($variant = $code),+);
    };
    (
        $name:ident,
        reserved [$($reserved:literal),* $(,)?],
        $($variant:ident = $code:literal),+ $(,)?
    ) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $name(u16);
        impl $name {
            $(pub const $variant: Self = Self($code);)+
            /// Retired codes: they never decode and are never reused.
            pub const RESERVED: &'static [u16] = &[$($reserved),*];
            pub const fn code(self) -> u16 { self.0 }
            pub const fn is_known(self) -> bool { false $(|| self.0 == $code)+ }
            /// Whether `code` is a retired code of this registry.
            pub const fn is_reserved(code: u16) -> bool {
                crate::wire::reserved_contains(Self::RESERVED, code)
            }
            /// This code, or `UnknownKind` when this build does not know it.
            pub const fn known(self) -> Result<Self, RoomScopedControlShapeError> {
                if self.is_known() { Ok(self) } else { Err(RoomScopedControlShapeError::UnknownKind(self.0)) }
            }
            /// The value `code` names, when this build knows it; a reserved code is
            /// `ReservedKind`.
            pub const fn from_code(code: u16) -> Result<Self, RoomScopedControlShapeError> {
                if Self::is_reserved(code) {
                    return Err(RoomScopedControlShapeError::ReservedKind(code));
                }
                Self(code).known()
            }
        }
        const _: () = {
            let mut index = 0;
            while index < $name::RESERVED.len() {
                assert!(!$name($name::RESERVED[index]).is_known(), "a reserved code is reused");
                index += 1;
            }
        };
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> { serializer.serialize_u16(self.0) }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let code = u16::deserialize(deserializer)?;
                if Self::is_reserved(code) {
                    return Err(serde::de::Error::custom(concat!(
                        "reserved ",
                        stringify!($name),
                        " code"
                    )));
                }
                Ok(Self(code))
            }
        }
    };
}

open_kind!(
    RoomScopedControlKind,
    // Retired codes: they never decode and are never reused (17, 26 and 34, below).
    // Code 3 (REVOCATION_CUTOFF, a channel's record of a loss) is retired:
    // ADR 0066 judges a loss by its signed time alone.
    reserved[3, 17, 26, 34],
    DENIAL = 1,
    OBSERVED_UNBAN = 2,
    CHANNEL_ACCESS_GRANTED = 4,
    TARGET_INVITE_CREATED = 5,
    TARGET_INVITE_ACCEPTED = 6,
    TARGET_INVITE_CANCELLED = 7,
    SPACE_CREATED = 8,
    CHANNEL_CREATED = 9,
    CHANNEL_KEY_EPOCH = 10,
    // ADR 0055 plan slice S20: categories and channel ordering. Category
    // lifecycle sits in SPACE_GOVERNANCE (a category is Space-wide
    // organisation); a channel's placement sits in that channel's own
    // CHANNEL_AUTHORITY scope, beside CHANNEL_CREATED, so a channel nobody
    // may see stays out of the Space scope entirely.
    CATEGORY_CREATED = 11,
    CATEGORY_UPDATED = 12,
    CATEGORY_ARCHIVED = 13,
    CHANNEL_PLACEMENT_SET = 14,
    // ADR 0055 plan slice S24a, owner decision 22: the members-only Space
    // avatar. Lives in SPACE_GOVERNANCE alongside the category actions above,
    // not a scope of its own.
    SPACE_AVATAR_SET = 15,
    // ADR 0055 plan slice S25a, owner decision 23: the Space join policy.
    // Also SPACE_GOVERNANCE, not a scope of its own -- Space-wide governance
    // like the category and avatar actions above, not something that gates
    // visibility the way a channel does.
    SPACE_JOIN_POLICY_SET = 16,
    // Code 17 (CHANNEL_KEY_EPOCH_SEALED, plan slices S27b1-S27b2) is retired
    // and reserved, above: sealed epoch keys travel in the sealer's own writer
    // lane (`crate::room_scoped_writer::RoomScopedWriterActionKind::KEYS_SEALED`,
    // P-KEY-BUNDLE D4), and a control naming 17 never decodes.
    // ADR 0055 plan slice S33a, owner decision 30: Space roles and the system
    // Admin class. All seven live in SPACE_GOVERNANCE: a role is Space-wide
    // and names no channel, and an Admin reads every channel without any
    // channel operation saying so.
    ROLE_DEFINED = 18,
    ROLE_UPDATED = 19,
    ROLE_DELETED = 20,
    ROLE_ASSIGNED = 21,
    ROLE_UNASSIGNED = 22,
    ADMIN_APPOINTED = 23,
    ADMIN_REMOVED = 24,
    // ADR 0055 plan slice S34c, owner decision 32: a channel's access list
    // lives in that channel's own CHANNEL_AUTHORITY scope beside
    // CHANNEL_ACCESS_GRANTED, which this revokes one grant of, so nobody the
    // channel does not admit learns who may read it.
    CHANNEL_ACCESS_REVOKED = 25,
    // Code 26 (SPACE_MAILBOX_ROUTE, plan milestone M07) is retired and
    // reserved, above: ADR 0057 removed the Space mailbox inbox, and Space
    // messages reach an offline member from any online one.
    // ADR 0055 plan slice S35: the history a new member reads. Space-wide
    // governance in SPACE_GOVERNANCE beside SPACE_JOIN_POLICY_SET, whose
    // shape, authority and conflict rule it mirrors.
    SPACE_HISTORY_POLICY_SET = 27,
    // ADR 0055 plan slice S41a: a channel's name, topic and deletion live in
    // its own CHANNEL_AUTHORITY scope, which only its readers receive; the
    // Space's name and deletion in SPACE_GOVERNANCE. Owner decision 14's
    // encrypted metadata publication is withdrawn for them.
    CHANNEL_UPDATED = 28,
    CHANNEL_ARCHIVED = 29,
    SPACE_UPDATED = 30,
    SPACE_ARCHIVED = 31,
    // ADR 0055 plan slice S41a: a channel's pins, an observed-remove set in
    // its own CHANNEL_AUTHORITY scope.
    MESSAGE_PINNED = 32,
    MESSAGE_UNPINNED = 33,
    // Code 34 (DEVICE_REVOKED, a room-level device loss) is retired and
    // reserved, above: ADR 0062 closes a removed device's future through its
    // account's signed governance and never re-judges its past in a Space.
    // ADR 0063: the owner offers the Space to another member, in
    // SPACE_GOVERNANCE beside the Admin controls only the owner authors; the
    // heir's OWNERSHIP_ACCEPTED (59) moves it, and either side closes the
    // offer (61). What an acceptance takes from the old owner is judged by
    // its signed time (ADR 0066), as for an Admin removal.
    // Odd codes: they change who owns the Space.
    OWNERSHIP_OFFERED = 35,
    // Test round 1, T34: the Space's word filter -- its settings and its
    // entries, a page at a time -- in SPACE_GOVERNANCE, since every member
    // enforces it; a moderator's approval of a message it holds, in the
    // message's own CHANNEL_AUTHORITY scope beside its pins.
    WORD_FILTER_SET = 36,
    WORD_FILTER_ENTRIES_SET = 37,
    MESSAGE_APPROVED = 38,
    // P-SPACE-CHECKPOINTS section 2: a semantic checkpoint of a governance
    // scope, in that scope -- SPACE_GOVERNANCE, or since slice SC5 a
    // channel's CHANNEL_AUTHORITY for its own. An even code: an older build
    // stores it without effect and keeps its full history.
    GOVERNANCE_CHECKPOINT = 40,
    SPACE_EVERYONE_PERMISSIONS_SET = 41,
    // 6e E1: a join link's creation and its revocation, in SPACE_GOVERNANCE.
    // Even codes: an older build stores them without effect.
    JOIN_LINK_CREATED = 42,
    CHANNEL_PERMISSION_OVERRIDE_SET = 43,
    JOIN_LINK_REVOKED = 44,
    // P-MODERATION-SCALE: a member's purge and the new-member wait in
    // SPACE_GOVERNANCE, a prune and slow mode in the channel's own
    // CHANNEL_AUTHORITY scope. Odd codes: they change what content counts.
    MEMBER_PURGED = 45,
    CONTENT_PRUNED = 47,
    CHANNEL_SLOW_MODE_SET = 49,
    SPACE_INFRASTRUCTURE_SET = 50,
    NEW_MEMBER_WAIT_SET = 51,
    // ADR 0061: a category's permission override in SPACE_GOVERNANCE, read
    // by reference by every channel synced with the category, and a
    // channel's sync with its category in its own CHANNEL_AUTHORITY scope.
    // Odd codes: they change what members may do.
    CATEGORY_PERMISSION_OVERRIDE_SET = 53,
    CHANNEL_PERMISSION_SYNC_SET = 55,
    // ADR 0062 R3: a sibling fixes a removed device's past in SPACE_GOVERNANCE.
    // Odd: it changes what counts.
    DEVICE_PAST_FIXED = 57,
    OWNERSHIP_ACCEPTED = 59,
    OWNERSHIP_OFFER_CLOSED = 61,
    // Soundboard (2026-11-18): a Space's pack, one record per sound, in
    // SPACE_GOVERNANCE.
    SPACE_SOUND_ADDED = 62,
    // Plan slice S1 (note 33 section 5): an app room's pin, one latest-state
    // record per channel. Odd: it changes which app and state epoch its
    // readers run, so a build that does not know it stops managing the Space.
    CHANNEL_APP_SET = 63,
    SPACE_SOUND_UPDATED = 64,
    SPACE_SOUND_REMOVED = 65,
    // ADR 0066 section 7 (review G2): the owner voids one loss, which then
    // takes nothing. In SPACE_GOVERNANCE; odd: it changes what counts.
    LOSS_VOIDED = 67,
    // Threads and forum channels (docs/design/threads.md): a thread's
    // latest-state settings and a forum's tag list, in the channel's own
    // CHANNEL_AUTHORITY scope. Even: an older build stores them without effect
    // and shows the thread's messages inline.
    THREAD_CREATED = 66,
    THREAD_UPDATED = 68,
    FORUM_TAGS_SET = 70,
    // Moderation pack (2026-11-27): a member's timeout and the Space's join
    // guard (lockdown and join rate), in SPACE_GOVERNANCE. Odd: they change
    // what content counts and who joins.
    MEMBER_TIMED_OUT = 69,
    SPACE_JOIN_GUARD_SET = 71,
    // AutoMod (2026-11-27): the link filter, mention limit and spam rules
    // beside the word filter, in SPACE_GOVERNANCE. Even codes: an older build
    // stores them without effect and keeps its full history.
    AUTOMOD_SET = 72,
    AUTOMOD_LINK_DOMAINS_SET = 74,
    // Space onboarding (docs/design/space-onboarding.md): the Space's
    // welcome, rules and questions, and a member's acceptance of them, in
    // SPACE_GOVERNANCE. Odd: they change what content counts.
    ONBOARDING_SET = 73,
    ONBOARDING_ACCEPTED = 75,
    // Hostile audit review of land/c2 (B1.3): a step of its author device's own Space chain
    // that opens a new channel-creation bucket, in SPACE_GOVERNANCE. Odd: it changes which
    // creations count.
    CREATION_BUCKET_OPENED = 77,
    // "My sounds": whether a Space's members may play their own sounds in its
    // voice channels, one latest-state record in SPACE_GOVERNANCE beside the
    // sound pack. Even: an older build stores it without effect and keeps
    // allowing them, as a Space without the record does.
    SPACE_PERSONAL_SOUNDS_SET = 78
);
// Test round 1, T34: how a word-filter entry matches -- a whole word, or a
// word's start, for suffixed forms -- and what a match does: masks the
// matched text, holds the message for review, or holds it and has an honest
// sender refuse to send it.
open_kind!(RoomWordFilterMatch, WORD = 1, PREFIX = 2);
open_kind!(RoomWordFilterAction, MASK = 1, HOLD = 2, BLOCK = 3);
// Test round 1, T34 and T37: the built-in word lists a Space may switch on.
// A rule names a list and never carries its words.
open_kind!(RoomWordFilterPresetList, ENGLISH = 1, TURKISH = 2);
// AutoMod (2026-11-27): how the link filter reads a message's links -- off,
// every link, only the listed domains, or every link but the listed domains --
// and what a link, mention or spam violation does: hold the message for
// review, or hold it and have an honest sender refuse to send it. Spam
// violations always hold.
open_kind!(
    RoomAutoModLinkMode,
    OFF = 1,
    BLOCK_ALL = 2,
    ALLOW = 3,
    BLOCK = 4
);
open_kind!(RoomAutoModAction, HOLD = 1, BLOCK = 2);
// ADR 0055 plan slice S34c, owner decisions 32 and 34: what one channel
// access grant lets its grantee do there. A grantee reads and writes when any
// of its grants is `READ_WRITE`; an announcement channel is a grant to
// everyone `READ_ONLY` beside a role's `READ_WRITE`.
open_kind!(RoomChannelAccessMode, READ_WRITE = 1, READ_ONLY = 2);
// ADR 0055 plan slice S25a, owner decision 23: the Space join policy, today
// the three values the owner decided on; a future policy (such as a
// password-gated join) gets its own code without a wire-breaking change to
// the enclosing `RoomSpaceJoinPolicySetAction`. `INVITE_ONLY` is also the
// implicit default a Space with no admitted `SPACE_JOIN_POLICY_SET` reads as
// -- see `hub_room::scoped_space::ScopedSpaceState::join_policy` -- so a
// Space is invite-only until its owner explicitly opens it, never the other
// way around. This slice (S25a) defines and reduces the policy value only;
// what an `APPROVAL`/`OPEN` policy actually lets a non-member do (the join
// link, request intake and approval) is S25b.
open_kind!(
    RoomScopedJoinPolicy,
    INVITE_ONLY = 1,
    APPROVAL = 2,
    OPEN = 3
);
// ADR 0055 owner decision 28: `GRANT_REVOKED` in the Space scope is a kick,
// `ACCOUNT_BANNED` a ban, and `MEMBER_LEFT` a member's own voluntary exit --
// authored by its own subject, needing no permission bit, ending the named
// membership incarnation with a cutoff of the subject's own chains like a
// kick does, and never a ban.
open_kind!(
    RoomScopedDenialKind,
    GRANT_REVOKED = 1,
    ACCOUNT_BANNED = 2,
    MEMBER_LEFT = 3
);
// A single variant today; a future authority scheme gets its own code
// without a wire-breaking change to the enclosing action.
open_kind!(RoomSpaceCreatedKind, GENESIS = 1);
open_kind!(RoomChannelCreatedKind, GENESIS = 1);
// Plan milestone M12: what a channel carries, fixed by its CHANNEL_CREATED
// and changed by no later operation. A text channel carries messages and
// attachments, a voice channel live voice for the members who may read it,
// and an app room (plan slice S1) carries its pinned mini app's writer lanes
// and, like a voice channel, a live session for the members who may read it;
// who sees either follows its channel access (ADR 0055 owner decision 32).
// A forum channel (docs/design/threads.md) lists its threads (posts) at the
// top level; an older build sees an unknown type and shows "needs a newer
// version".
open_kind!(RoomChannelType, TEXT = 1, VOICE = 2, APP = 3, FORUM = 4);
// Mirrors RoomChannelCreatedKind: a single variant today, room to add one
// without breaking RoomCategoryCreatedAction's own wire shape.
open_kind!(RoomCategoryCreatedKind, GENESIS = 1);
// Why this epoch replaced the previous one (ADR 0055 owner decision 20).
// MEMBERSHIP_CHANGED/ROTATED name the previous epoch; INITIAL does not.
open_kind!(
    ChannelKeyEpochReasonKind,
    INITIAL = 1,
    MEMBERSHIP_CHANGED = 2,
    ROTATED = 3
);

/// Maps a shape error to the codec's: an unknown kind or value code makes the
/// body unknown, anything else malformed.
fn control_shape_error(
    error: RoomScopedControlShapeError,
    reason: &'static str,
) -> CanonicalShapeError {
    match error {
        RoomScopedControlShapeError::UnknownKind(code) => CanonicalShapeError::unknown(code),
        _ => CanonicalShapeError::new(reason),
    }
}

/// A governance action: its own core, then its extension region.
macro_rules! canonical {
    ($body:ty, $name:literal, $limit:ident $(, $reason:literal)? $(; nested = $nested:expr)?) => {
        canonical_body!(
            $body,
            $name,
            $limit + SMALL_EXTENSION_BYTES,
            <$body>::validate_shape => |error| {
                control_shape_error(error, control_reason!($($reason)?))
            };
            ext = SMALL_EXTENSION_BYTES
            $(; nested = $nested)?
        );
    };
}

macro_rules! control_reason {
    () => {
        "invalid scoped control body"
    };
    ($reason:literal) => {
        $reason
    };
}

canonical!(
    RoomScopedDenialAction,
    "room-scoped-denial-action-v1",
    ROOM_SCOPED_DENIAL_ACTION_BYTES
);
canonical!(
    RoomObservedUnbanAction,
    "room-observed-unban-action-v1",
    ROOM_OBSERVED_UNBAN_ACTION_BYTES
);
canonical!(
    RoomDevicePastFixedAction,
    "room-device-past-fixed-action-v1",
    ROOM_DEVICE_PAST_FIXED_ACTION_BYTES
);
canonical!(
    RoomChannelAccessGrantedAction,
    "room-channel-access-granted-action-v1",
    ROOM_CHANNEL_ACCESS_GRANTED_ACTION_BYTES
);
canonical!(
    RoomChannelAccessRevokedAction,
    "room-channel-access-revoked-action-v1",
    ROOM_CHANNEL_ACCESS_REVOKED_ACTION_BYTES
);
canonical!(
    RoomTargetInviteAction,
    "room-target-invite-action-v1",
    ROOM_TARGET_INVITE_BODY_BYTES,
    "invalid target invite"
);
canonical!(
    RoomTargetInviteAcceptanceAction,
    "room-target-invite-acceptance-v1",
    ROOM_TARGET_INVITE_ACCEPTANCE_BODY_BYTES,
    "invalid target invite acceptance";
    nested = |value: &RoomTargetInviteAcceptanceAction| crate::codec::validate_nested_body(&value.request)
);
canonical!(
    RoomTargetInviteCancellationAction,
    "room-target-invite-cancellation-v1",
    ROOM_TARGET_INVITE_CANCELLATION_BODY_BYTES,
    "invalid target invite cancellation"
);
canonical!(
    RoomSpaceCreatedAction,
    "room-space-created-action-v1",
    ROOM_SPACE_CREATED_ACTION_BYTES,
    "invalid space created action"
);
canonical!(
    RoomChannelCreatedAction,
    "room-channel-created-action-v1",
    ROOM_CHANNEL_CREATED_ACTION_BYTES,
    "invalid channel created action"
);
canonical!(
    RoomCategoryCreatedAction,
    "room-category-created-action-v1",
    ROOM_CATEGORY_CREATED_ACTION_BYTES,
    "invalid category created action"
);
canonical!(
    RoomCategoryUpdatedAction,
    "room-category-updated-action-v1",
    ROOM_CATEGORY_UPDATED_ACTION_BYTES,
    "invalid category updated action"
);
canonical!(
    RoomCategoryArchivedAction,
    "room-category-archived-action-v1",
    ROOM_CATEGORY_ARCHIVED_ACTION_BYTES,
    "invalid category archived action"
);
canonical!(
    RoomChannelPlacementSetAction,
    "room-channel-placement-set-action-v1",
    ROOM_CHANNEL_PLACEMENT_SET_ACTION_BYTES,
    "invalid channel placement set action"
);
crate::codec::canonical_body!(
    ChannelKeyEpochAnnouncementAction, "channel-key-epoch-announcement-action-v1",
    CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES + CHANNEL_KEY_EPOCH_EXTENSION_BYTES,
    Self::validate_shape => |_| CanonicalShapeError::new("invalid channel key epoch announcement");
    ext = CHANNEL_KEY_EPOCH_EXTENSION_BYTES;
    nested = |value: &ChannelKeyEpochAnnouncementAction| match &value.ext.audience_root {
        Some(root) => crate::codec::validate_nested_body(root),
        None => Ok(()),
    }
);
canonical!(
    RoomSpaceAvatarSetAction,
    "room-space-avatar-set-action-v1",
    ROOM_SPACE_AVATAR_SET_ACTION_BYTES,
    "invalid space avatar set action"
);
canonical!(
    RoomSpaceJoinPolicySetAction,
    "room-space-join-policy-set-action-v1",
    ROOM_SPACE_JOIN_POLICY_SET_ACTION_BYTES,
    "invalid space join policy set action"
);
canonical!(
    RoomSpaceHistoryPolicySetAction,
    "room-space-history-policy-set-action-v1",
    ROOM_SPACE_HISTORY_POLICY_SET_ACTION_BYTES
);
canonical!(
    RoomChannelUpdatedAction,
    "room-channel-updated-action-v1",
    ROOM_CHANNEL_UPDATED_ACTION_BYTES,
    "invalid scoped control body"
);
canonical!(
    RoomChannelArchivedAction,
    "room-channel-archived-action-v1",
    ROOM_CHANNEL_ARCHIVED_ACTION_BYTES
);
canonical!(
    RoomSpaceUpdatedAction,
    "room-space-updated-action-v1",
    ROOM_SPACE_UPDATED_ACTION_BYTES
);
canonical!(
    RoomSpaceArchivedAction,
    "room-space-archived-action-v1",
    ROOM_SPACE_ARCHIVED_ACTION_BYTES
);
canonical!(
    RoomMessagePinnedAction,
    "room-message-pinned-action-v1",
    ROOM_MESSAGE_PINNED_ACTION_BYTES
);
canonical!(
    RoomMessageUnpinnedAction,
    "room-message-unpinned-action-v1",
    ROOM_MESSAGE_UNPINNED_ACTION_BYTES
);
canonical!(
    RoomCreationBucketOpenedAction,
    "room-creation-bucket-opened-action-v1",
    ROOM_CREATION_BUCKET_OPENED_ACTION_BYTES
);
canonical!(
    RoomLossVoidedAction,
    "room-loss-voided-action-v1",
    ROOM_LOSS_VOIDED_ACTION_BYTES
);
canonical!(
    RoomWordFilterSetAction,
    "room-word-filter-set-action-v1",
    ROOM_WORD_FILTER_SET_ACTION_BYTES
);
canonical!(
    RoomWordFilterEntriesSetAction,
    "room-word-filter-entries-set-action-v1",
    ROOM_WORD_FILTER_ENTRIES_SET_ACTION_BYTES
);
canonical!(
    RoomAutoModSetAction,
    "room-automod-set-action-v1",
    ROOM_AUTOMOD_SET_ACTION_BYTES
);
canonical!(
    RoomAutoModLinkDomainsSetAction,
    "room-automod-link-domains-set-action-v1",
    ROOM_AUTOMOD_LINK_DOMAINS_SET_ACTION_BYTES
);
canonical!(
    RoomMessageApprovedAction,
    "room-message-approved-action-v1",
    ROOM_MESSAGE_APPROVED_ACTION_BYTES
);
canonical!(
    RoomGovernanceCheckpointAction,
    "room-governance-checkpoint-action-v1",
    ROOM_GOVERNANCE_CHECKPOINT_ACTION_BYTES
);
canonical!(
    RoomRoleDefinedAction,
    "room-role-defined-action-v1",
    ROOM_ROLE_DEFINED_ACTION_BYTES,
    "invalid scoped control body"
);
canonical!(
    RoomRoleUpdatedAction,
    "room-role-updated-action-v1",
    ROOM_ROLE_UPDATED_ACTION_BYTES,
    "invalid scoped control body"
);
canonical!(
    RoomRoleDeletedAction,
    "room-role-deleted-action-v1",
    ROOM_ROLE_DELETED_ACTION_BYTES
);
canonical!(
    RoomRoleAssignedAction,
    "room-role-assigned-action-v1",
    ROOM_ROLE_ASSIGNED_ACTION_BYTES
);
canonical!(
    RoomRoleUnassignedAction,
    "room-role-unassigned-action-v1",
    ROOM_ROLE_UNASSIGNED_ACTION_BYTES
);
canonical!(
    RoomSpaceSoundAddedAction,
    "room-space-sound-added-action-v1",
    ROOM_SPACE_SOUND_ADDED_ACTION_BYTES,
    "invalid sound pack record"
);
canonical!(
    RoomSpaceSoundUpdatedAction,
    "room-space-sound-updated-action-v1",
    ROOM_SPACE_SOUND_UPDATED_ACTION_BYTES,
    "invalid sound pack record"
);
canonical!(
    RoomSpaceSoundRemovedAction,
    "room-space-sound-removed-action-v1",
    ROOM_SPACE_SOUND_REMOVED_ACTION_BYTES,
    "invalid sound pack record"
);
canonical!(
    SpacePersonalSoundsSet,
    "space-personal-sounds-set-v1",
    SPACE_PERSONAL_SOUNDS_SET_ACTION_BYTES,
    "invalid sound pack record"
);
canonical!(
    RoomThreadCreatedAction,
    "room-thread-created-action-v1",
    ROOM_THREAD_CREATED_ACTION_BYTES,
    "invalid thread record"
);
canonical!(
    RoomThreadUpdatedAction,
    "room-thread-updated-action-v1",
    ROOM_THREAD_UPDATED_ACTION_BYTES,
    "invalid thread record"
);
canonical!(
    RoomForumTagsSetAction,
    "room-forum-tags-set-action-v1",
    ROOM_FORUM_TAGS_SET_ACTION_BYTES,
    "invalid forum tags record"
);
canonical!(
    RoomAdminAppointedAction,
    "room-admin-appointed-action-v1",
    ROOM_ADMIN_APPOINTED_ACTION_BYTES
);
canonical!(
    RoomAdminRemovedAction,
    "room-admin-removed-action-v1",
    ROOM_ADMIN_REMOVED_ACTION_BYTES
);
canonical!(
    RoomOwnershipOfferedAction,
    "room-ownership-offered-action-v1",
    ROOM_OWNERSHIP_OFFERED_ACTION_BYTES
);
canonical!(
    RoomOwnershipAcceptedAction,
    "room-ownership-accepted-action-v1",
    ROOM_OWNERSHIP_ACCEPTED_ACTION_BYTES
);
canonical!(
    RoomOwnershipOfferClosedAction,
    "room-ownership-offer-closed-action-v1",
    ROOM_OWNERSHIP_OFFER_CLOSED_ACTION_BYTES
);
impl private::Sealed for SpaceTitleRecordSigned {}
impl CanonicalBody for SpaceTitleRecordSigned {
    const BODY_NAME: &'static str = "space-title-record-signed-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = SPACE_TITLE_RECORD_SIGNED_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Ok(())
    }
}
impl private::Sealed for RoomScopedGenesisIdBody {}
impl CanonicalBody for RoomScopedGenesisIdBody {
    const BODY_NAME: &'static str = "room-scoped-genesis-id-body-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_GENESIS_ID_BODY_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|error| control_shape_error(error, "invalid space genesis id body"))
    }
}
impl private::Sealed for RoomScopedControlAction {}
impl CanonicalBody for RoomScopedControlAction {
    const BODY_NAME: &'static str = "room-scoped-control-action-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_CONTROL_ACTION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = ROOM_SCOPED_CONTROL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    /// An action this build does not know leaves the wrapper well formed:
    /// [`RoomScopedControlAction::decode`] reports it.
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        match self.decode() {
            Ok(_) | Err(CanonicalWireError::Unknown(_)) => {}
            Err(_) => return Err(CanonicalShapeError::new("invalid scoped control wrapper")),
        }
        if self
            .ext
            .anchor
            .as_ref()
            .is_some_and(|anchor| anchor.validate_shape().is_err())
        {
            return Err(CanonicalShapeError::new("invalid scoped control anchor"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopedControlShapeError {
    #[error("scoped control kind or value {0} is unknown to this build")]
    UnknownKind(u16),
    #[error("scoped control kind or value {0} is retired and reserved")]
    ReservedKind(u16),
    #[error("zero scoped control identifier")]
    ZeroIdentifier,
    #[error("denial grant does not match its kind")]
    InvalidGrant,
    #[error("chain cutoffs must be nonzero and strictly ascending by chain")]
    InvalidChainCutoffs,
    #[error("observed bans must be nonempty, sorted, unique and nonzero")]
    InvalidObservedBans,
    #[error("target invite expiry must be nonzero")]
    InvalidInviteExpiry,
    #[error("space genesis creator selectors or nonce are zero")]
    InvalidGenesis,
    #[error("bounded display name is empty or malformed")]
    InvalidDisplayName,
    #[error("channel id body is invalid")]
    InvalidChannel,
    #[error("inline signed target join request is invalid")]
    InvalidJoinRequest,
    #[error("channel key epoch id body is invalid")]
    InvalidChannelKeyEpoch,
    #[error("channel key epoch reason and previous-epoch selector do not match")]
    InvalidEpochReason,
    #[error("category id body is invalid")]
    InvalidCategory,
    #[error("order key is empty, non-ASCII or over the configured bound")]
    InvalidOrderKey,
    #[error("category update names neither a new name nor a new order key")]
    EmptyCategoryUpdate,
    #[error("space avatar image reference is invalid")]
    InvalidSpaceAvatarImage,
    #[error("cover focal point is outside 0..=100")]
    InvalidCoverFocalPoint,
    #[error("space avatar ciphertext size is inconsistent with its image reference")]
    InvalidCiphertextSize,
    #[error("channel update names no new name, topic or icon")]
    EmptyChannelUpdate,
    #[error("channel app pin names no bundle or one past its compressed-size cap")]
    InvalidChannelApp,
    #[error("governance checkpoint covers no chain or holds no state row")]
    EmptyCheckpoint,
    #[error("governance checkpoint names zero rules version")]
    ZeroCheckpointRules,
    #[error("channel topic is padded or holds a control character other than a line feed")]
    InvalidChannelTopic,
    #[error("role colour is past 0xFFFFFF")]
    InvalidRoleColor,
    #[error("icon id is not kebab-case ASCII within its bound")]
    InvalidIconId,
    #[error("sound name is empty, padded or holds control characters")]
    InvalidSoundName,
    #[error("sound emoji is empty, padded, control-bearing or more than one grapheme")]
    InvalidSoundEmoji,
    #[error("sound clip reference is outside its size or duration bounds")]
    InvalidSoundClip,
    #[error("thread title is empty, padded, control-bearing or over 100 characters")]
    InvalidThreadTitle,
    #[error("thread update sets no field")]
    EmptyThreadUpdate,
    #[error("forum tags are malformed, unordered, repeated or required while empty")]
    InvalidForumTags,
    #[error("word filter entry is padded, holds a control character or `*`, or no letter")]
    InvalidWordFilterEntry,
    #[error("word filter presets are not strictly ascending by list")]
    InvalidWordFilterPresets,
    #[error("word filter hold retention is outside 1 to 90 days")]
    InvalidWordFilterHoldDays,
    #[error("word filter page is past the last page")]
    InvalidWordFilterPage,
    #[error("automod link domain is not a normalised lowercase host")]
    InvalidAutoModDomain,
    #[error("automod link domains are not strictly ascending")]
    InvalidAutoModDomains,
    #[error("automod exempt roles are not strictly ascending")]
    InvalidAutoModExemptRoles,
    #[error("automod mention limit is outside 0 to 50")]
    InvalidAutoModMentionLimit,
    #[error("automod repeat rule is outside 0 to 20 copies in 1 to 300 seconds")]
    InvalidAutoModRepeat,
    #[error("automod rate limit is outside 0 to 100 messages")]
    InvalidAutoModRate,
    #[error("automod link mode or action is unknown")]
    InvalidAutoModSetting,
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedControlDecodeError {
    #[error("invalid scoped governance envelope")]
    InvalidEnvelope,
    #[error("scoped control action cannot appear in this partition")]
    WrongScope,
    #[error("target invite expiry must be after signed issuance time")]
    InvalidInviteWindow,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}

#[derive(Debug, thiserror::Error)]
pub enum RoomTargetInviteTimeError {
    #[error("scoped operation is not a target invitation")]
    NotTargetInvite,
    #[error("signed acceptance precedes invitation issuance")]
    BeforeIssue,
    #[error("signed acceptance is at or after invitation expiry")]
    Expired,
    #[error(transparent)]
    InvalidInvite(#[from] RoomScopedControlDecodeError),
}

#[derive(Debug, thiserror::Error)]
pub enum RoomTargetInviteContextError {
    #[error("target invite context has the wrong control action")]
    WrongAction,
    #[error("target invite, request and acceptance bindings do not match")]
    BindingMismatch,
    #[error(transparent)]
    Control(#[from] RoomScopedControlDecodeError),
    #[error(transparent)]
    Time(#[from] RoomTargetInviteTimeError),
}

#[derive(Debug, thiserror::Error)]
pub enum RoomSpaceCreatedContextError {
    #[error("space genesis context has the wrong control action")]
    WrongAction,
    #[error("space genesis operation, grant or room binding does not match")]
    BindingMismatch,
    #[error(transparent)]
    Control(#[from] RoomScopedControlDecodeError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}

#[derive(Debug, thiserror::Error)]
pub enum RoomChannelCreatedContextError {
    #[error("channel created context has the wrong control action")]
    WrongAction,
    #[error("channel scope, channel id or channel proof binding does not match")]
    BindingMismatch,
    #[error(transparent)]
    Control(#[from] RoomScopedControlDecodeError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}

#[derive(Debug, thiserror::Error)]
pub enum RoomCategoryCreatedContextError {
    #[error("category created context has the wrong control action")]
    WrongAction,
    #[error("category id body names a different room than the enclosing scope")]
    BindingMismatch,
    #[error(transparent)]
    Control(#[from] RoomScopedControlDecodeError),
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelKeyEpochContextError {
    #[error("channel key epoch context has the wrong control action")]
    WrongAction,
    #[error("channel key epoch scope, channel or issuer binding does not match")]
    BindingMismatch,
    #[error("channel key epoch names a previous epoch but none was supplied for comparison")]
    MissingPreviousEpoch,
    #[error(
        "channel key epoch is not one above its named previous epoch, or an initial one is not 1"
    )]
    EpochNotNext,
    #[error(transparent)]
    Control(#[from] RoomScopedControlDecodeError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedDenialContextError {
    #[error("denial or revocation cutoff context has the wrong control action")]
    WrongAction,
    #[error("denial author, subject or revocation cutoff record binding does not match")]
    BindingMismatch,
    #[error(transparent)]
    Control(#[from] RoomScopedControlDecodeError),
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedRoleContextError {
    #[error("role or Admin context has the wrong control action")]
    WrongAction,
    #[error("role, assignment or appointment reference or room binding does not match")]
    BindingMismatch,
    #[error(transparent)]
    Control(#[from] RoomScopedControlDecodeError),
}

#[derive(Debug, thiserror::Error)]
pub enum RoomOwnershipContextError {
    #[error("ownership record context has the wrong control action")]
    WrongAction,
    #[error("ownership record does not bind its offer, heir or room")]
    BindingMismatch,
    #[error(transparent)]
    Control(#[from] RoomScopedControlDecodeError),
}

#[derive(Debug, thiserror::Error)]
pub enum RoomChannelAccessContextError {
    #[error("channel access context has the wrong control action")]
    WrongAction,
    #[error("channel access revocation's grant or channel binding does not match")]
    BindingMismatch,
    #[error(transparent)]
    Control(#[from] RoomScopedControlDecodeError),
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedPinContextError {
    #[error("pin context has the wrong control action")]
    WrongAction,
    #[error("unpin's pin or channel binding does not match")]
    BindingMismatch,
    #[error(transparent)]
    Control(#[from] RoomScopedControlDecodeError),
}

mod access;
pub use access::*;
mod creation;
pub use creation::*;
mod settings;
pub use settings::*;
mod roles;
pub use roles::*;
mod sounds;
pub use sounds::*;
mod threads;
pub use threads::*;
mod dispatch;
pub use dispatch::*;
mod context;
pub use context::*;
