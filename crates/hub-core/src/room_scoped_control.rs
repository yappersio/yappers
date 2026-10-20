//! Access, invitation and denial controls carried by scoped signed operations.
//! These checks bind canonical shape and partition, not effective authority.

pub use crate::space_infrastructure::RoomSpaceInfrastructureSetAction;

use crate::codec::canonical_body;
pub use crate::room_join_link::{RoomJoinLinkCreatedAction, RoomJoinLinkRevokedAction};
pub use crate::room_moderation_controls::{
    RoomChannelSlowModeSetAction, RoomContentPrunedAction, RoomMemberPurgedAction,
    RoomNewMemberWaitSetAction,
};
pub use crate::room_permission_controls::{
    RoomChannelPermissionOverrideSetAction, RoomPermissionOverrideTarget,
    RoomSpaceEveryonePermissionsSetAction,
};
use crate::wire::closed_u16_registry;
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
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, DeviceId, IrohEndpointId, MailboxInboxId,
        ManifestId, RoomCategoryId, RoomChannelId, RoomId, RoomOperationId,
    },
    limits::{
        CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES, MAX_KEY_BUNDLE_CHUNKS,
        ROOM_ADMIN_APPOINTED_ACTION_BYTES, ROOM_ADMIN_REMOVED_ACTION_BYTES,
        ROOM_CATEGORY_ARCHIVED_ACTION_BYTES, ROOM_CATEGORY_CREATED_ACTION_BYTES,
        ROOM_CATEGORY_UPDATED_ACTION_BYTES, ROOM_CHANNEL_ACCESS_GRANTED_ACTION_BYTES,
        ROOM_CHANNEL_ACCESS_REVOKED_ACTION_BYTES, ROOM_CHANNEL_ARCHIVED_ACTION_BYTES,
        ROOM_CHANNEL_CREATED_ACTION_BYTES, ROOM_CHANNEL_PLACEMENT_SET_ACTION_BYTES,
        ROOM_CHANNEL_UPDATED_ACTION_BYTES, ROOM_DEVICE_REVOKED_ACTION_BYTES,
        ROOM_GOVERNANCE_CHECKPOINT_ACTION_BYTES, ROOM_ICON_ID_BYTES,
        ROOM_MESSAGE_APPROVED_ACTION_BYTES, ROOM_MESSAGE_PINNED_ACTION_BYTES,
        ROOM_MESSAGE_UNPINNED_ACTION_BYTES, ROOM_OBSERVED_UNBAN_ACTION_BYTES,
        ROOM_OWNERSHIP_TRANSFERRED_ACTION_BYTES, ROOM_REVOCATION_CUTOFF_ACTION_BYTES,
        ROOM_ROLE_ASSIGNED_ACTION_BYTES, ROOM_ROLE_DEFINED_ACTION_BYTES,
        ROOM_ROLE_DELETED_ACTION_BYTES, ROOM_ROLE_UNASSIGNED_ACTION_BYTES,
        ROOM_ROLE_UPDATED_ACTION_BYTES, ROOM_SCOPED_CHAIN_CUTOFFS, ROOM_SCOPED_CONTROL_BODY_BYTES,
        ROOM_SCOPED_CONTROL_EXTENSION_BYTES, ROOM_SCOPED_DENIAL_ACTION_BYTES,
        ROOM_SCOPED_GENESIS_ID_BODY_BYTES, ROOM_SCOPED_OBSERVED_BANS,
        ROOM_SPACE_ARCHIVED_ACTION_BYTES, ROOM_SPACE_AVATAR_SET_ACTION_BYTES,
        ROOM_SPACE_CREATED_ACTION_BYTES, ROOM_SPACE_HISTORY_POLICY_SET_ACTION_BYTES,
        ROOM_SPACE_JOIN_POLICY_SET_ACTION_BYTES, ROOM_SPACE_MAILBOX_ROUTE_ACTION_BYTES,
        ROOM_SPACE_UPDATED_ACTION_BYTES, ROOM_TARGET_INVITE_ACCEPTANCE_BODY_BYTES,
        ROOM_TARGET_INVITE_BODY_BYTES, ROOM_TARGET_INVITE_CANCELLATION_BODY_BYTES,
        ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS, ROOM_WORD_FILTER_ENTRIES_SET_ACTION_BYTES,
        ROOM_WORD_FILTER_ENTRY_BYTES, ROOM_WORD_FILTER_MAX_HOLD_DAYS,
        ROOM_WORD_FILTER_PAGE_ENTRIES, ROOM_WORD_FILTER_PAGES, ROOM_WORD_FILTER_PRESETS,
        ROOM_WORD_FILTER_SET_ACTION_BYTES, SMALL_EXTENSION_BYTES,
    },
    room::RoomName,
    room_category::RoomCategoryIdBody,
    room_channel::{RoomChannelName, RoomChannelTopic},
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_metadata::RoomAvatarContentRef,
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::RoomScopeKind,
    room_scoped_governance::UnknownGovernancePart,
    room_scoped_operation::{RoomScopedAnchor, RoomScopedGrantKind, SignedRoomScopedOperation},
    room_target_join::SignedRoomTargetJoinRequest,
    wire::{ChannelKeyHistoryLink, SpaceMailboxIntakeSecret, WireVersion},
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
    // Retired codes: they never decode and are never reused (17, below).
    reserved[17],
    DENIAL = 1,
    OBSERVED_UNBAN = 2,
    // ADR 0055 owner decisions 28 and 33: one channel's record of one
    // revocation -- a denial, a role or Admin removal, a role deletion or a
    // mask reduction in the Space scope, or since plan slice S34c an access
    // revocation of that channel's own -- for one of its subjects, in that
    // channel's own CHANNEL_AUTHORITY scope.
    REVOCATION_CUTOFF = 3,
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
    // lane (`crate::room_scoped_writer::RoomScopedWriterActionKind::KEYS_SEALED_V2`,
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
    // Plan milestone M07: a member's own hosted mailbox route, in
    // SPACE_GOVERNANCE so exactly the members learn its intake secret.
    SPACE_MAILBOX_ROUTE = 26,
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
    // ADR 0055 plan slice S37g, owner decision 88: a device loss, in
    // SPACE_GOVERNANCE -- another device of the same account stating that the
    // account revoked one of its devices, and that device's Space-scope chain
    // as it had admitted it. Each channel where the device holds a chain
    // records the loss through a REVOCATION_CUTOFF naming it.
    DEVICE_REVOKED = 34,
    // ADR 0055 plan slice S38: the owner hands the Space to another member,
    // in SPACE_GOVERNANCE beside the Admin controls only the owner authors.
    // Each channel records what it takes from the old owner through a
    // REVOCATION_CUTOFF naming it, as for an Admin removal.
    OWNERSHIP_TRANSFERRED = 35,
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
    NEW_MEMBER_WAIT_SET = 51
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
// attachments, a voice channel live voice for the members who may read it;
// who sees either follows its channel access (ADR 0055 owner decision 32).
open_kind!(RoomChannelType, TEXT = 1, VOICE = 2);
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

/// The last accepted position of one author chain of a denial's or a
/// revocation cutoff record's subject (ADR 0055 owner decisions 28 and 33):
/// its author states exactly what it had admitted, chain by chain, instead of
/// committing to a map a receiver would have to reconstruct.
/// `writer_membership_operation_id` absent names the subject's chain in the
/// enclosing operation's own scope -- its Space-scope chain in a denial, its
/// channel-authority chain in a channel's cutoff record; present, it names the
/// subject's writer lane under that membership incarnation in the record's
/// own channel (owner decision 31). A chain a list leaves out has cutoff 0
/// (nothing of it is accepted), so a listed chain always keeps at least its
/// first operation and one set of cutoffs has exactly one encoding.
///
/// `last_operation_id` names the chain's operation at `author_seq`, the tip
/// the author had admitted (ADR 0055 plan slice S46b): a device that forks
/// its chain signs two operations at one position, and only the tip's
/// predecessor path tells which of them the author kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedChainCutoff {
    pub writer_membership_operation_id: Option<RoomOperationId>,
    pub device_id: DeviceId,
    pub device_generation: u32,
    /// The chain's last accepted `author_seq`: an operation of the chain at
    /// or below it is judged with the permission it had, one above it loses
    /// that permission.
    pub author_seq: u64,
    /// The chain's operation at `author_seq`, the kept tip.
    pub last_operation_id: RoomOperationId,
}

impl RoomScopedChainCutoff {
    /// The chain this cutoff names; a list is strictly ascending by it.
    #[must_use]
    pub fn chain(&self) -> (Option<RoomOperationId>, DeviceId, u32) {
        (
            self.writer_membership_operation_id,
            self.device_id,
            self.device_generation,
        )
    }

    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self
            .writer_membership_operation_id
            .is_some_and(|membership| membership.as_bytes() == &[0; 32])
            || self.device_id.as_bytes() == &[0; 32]
            || self.device_generation == 0
            || self.author_seq == 0
            || self.last_operation_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::InvalidChainCutoffs);
        }
        Ok(())
    }
}

/// A denial's or a revocation cutoff record's chain cutoffs: at most
/// [`ROOM_SCOPED_CHAIN_CUTOFFS`] entries, strictly ascending by
/// [`RoomScopedChainCutoff::chain`].
pub type RoomScopedChainCutoffs = BoundedVec<RoomScopedChainCutoff, ROOM_SCOPED_CHAIN_CUTOFFS>;

fn validate_chain_cutoffs(
    cutoffs: &RoomScopedChainCutoffs,
) -> Result<(), RoomScopedControlShapeError> {
    let cutoffs = cutoffs.as_slice();
    for cutoff in cutoffs {
        cutoff.validate_shape()?;
    }
    if cutoffs
        .windows(2)
        .any(|pair| pair[0].chain() >= pair[1].chain())
    {
        return Err(RoomScopedControlShapeError::InvalidChainCutoffs);
    }
    Ok(())
}

/// Ends a subject's standing in the Space (ADR 0055 owner decision 28): a
/// kick (`GRANT_REVOKED`) or a leave (`MEMBER_LEFT`) ends the membership
/// incarnation it names, a ban (`ACCOUNT_BANNED`) names none and holds until
/// an unban observes it. In the Space scope `cutoffs` lists only the
/// subject's own Space-scope chains -- no channel id, lane or count, which
/// only the channel's own [`RoomRevocationCutoffAction`] carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedDenialAction {
    pub version: WireVersion,
    pub kind: RoomScopedDenialKind,
    pub subject_account_id: AccountId,
    /// The membership incarnation a kick or a leave ends: the subject's
    /// `TARGET_INVITE_ACCEPTED` operation.
    pub grant_operation_id: Option<RoomOperationId>,
    pub cutoffs: RoomScopedChainCutoffs,
    pub ext: OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomObservedUnbanAction {
    pub version: WireVersion,
    pub subject_account_id: AccountId,
    pub observed_ban_ids: BoundedVec<RoomOperationId, ROOM_SCOPED_OBSERVED_BANS>,
    pub ext: OpaqueExtensions,
}

/// One channel's cutoff record of a revocation for one of its subjects (ADR
/// 0055 owner decisions 28 and 33), in that channel's own scope so only its
/// members ever see it: the subject's channel-authority chains and writer
/// lanes in this channel, as the record's author had admitted them. The
/// revocation is a Space-scope denial of the subject, or a loss of something
/// the subject held: an unassignment or Admin removal of one of its grants, a
/// deletion or mask reduction of a role it holds, or (plan slice S34c) a
/// revocation of an access grant of this channel that gave it access.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRevocationCutoffAction {
    pub version: WireVersion,
    pub revocation_id: RoomOperationId,
    pub subject_account_id: AccountId,
    pub cutoffs: RoomScopedChainCutoffs,
    pub ext: OpaqueExtensions,
}

/// A device loss (ADR 0055 plan slice S37g, owner decision 88): the Space-scope
/// statement, by another device of the same account, that the account revoked
/// `device_id` at `device_generation` -- `revoking_manifest_id` names one of
/// the account's manifests in which that device is no longer active -- and
/// that device's own Space-scope chain as the author had admitted it. Its
/// chains in a channel travel in that channel's [`RoomRevocationCutoffAction`]
/// naming this loss, as a denial's do (owner decisions 28 and 33). `cutoffs`
/// holds at most the revoked device's own Space-scope chain, the one chain it
/// holds in this scope; an empty list cuts it at 0.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomDeviceRevokedAction {
    pub version: WireVersion,
    pub subject_account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub revoking_manifest_id: ManifestId,
    pub cutoffs: RoomScopedChainCutoffs,
    pub ext: OpaqueExtensions,
}

/// Whom one channel access grant names (ADR 0055 plan slice S34c, owner
/// decision 32): one membership incarnation of a member -- its
/// `TARGET_INVITE_ACCEPTED`, the Space genesis for the owner -- with which the
/// grant ends, every holder of a role, or every member. Manually tagged with
/// the closed codes 1, 2 and 3 followed by the variant's own fields, the shape
/// `RoomScopedAttachmentPermitResult` already uses. The tag stays closed: the
/// variant's fields sit inside the action's core, so a grantee this build does
/// not know cannot be skipped, and fails to decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomChannelAccessGrantee {
    Member {
        account_id: AccountId,
        membership_operation_id: RoomOperationId,
    },
    /// The role's `ROLE_DEFINED` operation.
    Role {
        role_id: RoomOperationId,
    },
    Everyone,
}

impl RoomChannelAccessGrantee {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        let zero = match self {
            Self::Member {
                account_id,
                membership_operation_id,
            } => {
                account_id.as_bytes() == &[0; 32] || membership_operation_id.as_bytes() == &[0; 32]
            }
            Self::Role { role_id } => role_id.as_bytes() == &[0; 32],
            Self::Everyone => false,
        };
        if zero {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

impl Serialize for RoomChannelAccessGrantee {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(2)?;
        match self {
            Self::Member {
                account_id,
                membership_operation_id,
            } => {
                tuple.serialize_element(&1_u16)?;
                tuple.serialize_element(&(account_id, membership_operation_id))?;
            }
            Self::Role { role_id } => {
                tuple.serialize_element(&2_u16)?;
                tuple.serialize_element(role_id)?;
            }
            Self::Everyone => {
                tuple.serialize_element(&3_u16)?;
                tuple.serialize_element(&())?;
            }
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for RoomChannelAccessGrantee {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct GranteeVisitor;
        impl<'de> Visitor<'de> for GranteeVisitor {
            type Value = RoomChannelAccessGrantee;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged channel access grantee")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let tag = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                match tag {
                    1 => {
                        let (account_id, membership_operation_id) = sequence
                            .next_element::<(AccountId, RoomOperationId)>()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        Ok(RoomChannelAccessGrantee::Member {
                            account_id,
                            membership_operation_id,
                        })
                    }
                    2 => {
                        let role_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        Ok(RoomChannelAccessGrantee::Role { role_id })
                    }
                    3 => {
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        Ok(RoomChannelAccessGrantee::Everyone)
                    }
                    _ => Err(de::Error::custom("unknown channel access grantee tag")),
                }
            }
        }
        deserializer.deserialize_tuple(2, GranteeVisitor)
    }
}

/// Grants channel access (ADR 0055 plan slice S34c, owner decisions 32 and
/// 34) in the channel's own `CHANNEL_AUTHORITY` scope: to `grantee`, with the
/// history entitlement it reads under (plan slice S35) and whether it may
/// also write there. The enclosing operation's id names this grant, which a
/// [`RoomChannelAccessRevokedAction`] names to end it. It assigns no
/// permission bit and exempts nobody from a denial; the owner and the Admin
/// class read and write every channel without one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelAccessGrantedAction {
    pub version: WireVersion,
    pub grantee: RoomChannelAccessGrantee,
    pub history: RoomHistoryEntitlement,
    pub mode: RoomChannelAccessMode,
    pub ext: OpaqueExtensions,
}

/// Revokes one channel access grant of its own channel (ADR 0055 plan slice
/// S34c, owner decision 32), naming the `CHANNEL_ACCESS_GRANTED` it saw. A
/// grant of the same grantee concurrent with it has no effect; what the
/// grant's subjects did in the channel is decided by this revocation's cutoff
/// records there, as for every other loss (owner decision 33).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelAccessRevokedAction {
    pub version: WireVersion,
    pub grant_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

extensions! {
    /// A [`RoomTargetInviteAction`]'s extension region.
    pub struct RoomTargetInviteExt {
        /// 6e E1: the join link this invite was minted through, critical: the invite has
        /// effect only while the link admits, which a build that does not know the field
        /// cannot judge.
        3 => link: RoomOperationId,
    }
}

/// The enclosing scoped operation supplies room, issuer and permission proof.
/// Its signed created_at_ms is the invitation's issued_at_ms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomTargetInviteAction {
    pub version: WireVersion,
    pub target_account_id: AccountId,
    pub invite_nonce: [u8; 32],
    pub expires_at_ms: u64,
    pub ext: RoomTargetInviteExt,
}

impl RoomTargetInviteAction {
    /// Standalone shape does not establish the enclosing issued/expiry interval.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.target_account_id.as_bytes() == &[0; 32] || self.invite_nonce == [0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if self.expires_at_ms == 0 {
            return Err(RoomScopedControlShapeError::InvalidInviteExpiry);
        }
        if self
            .ext
            .link
            .is_some_and(|link| link.as_bytes() == &[0; 32])
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Authoring default only; custom positive lifetimes remain representable.
pub fn default_room_target_invite_expiry(issued_at_ms: u64) -> Option<u64> {
    issued_at_ms.checked_add(ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS)
}

/// Signed accepted_at_ms is the enclosing public operation's created_at_ms.
/// This carrier does not resolve competing consumes or grant membership itself.
/// The inline request lets every replica verify requester identity and
/// signature without a side channel; `target_account_id` is denormalized so
/// admission can filter without decoding the nested signed request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomTargetInviteAcceptanceAction {
    pub version: WireVersion,
    pub invite_operation_id: RoomOperationId,
    pub target_account_id: AccountId,
    pub request: SignedRoomTargetJoinRequest,
    pub ext: OpaqueExtensions,
}

impl RoomTargetInviteAcceptanceAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.invite_operation_id.as_bytes() == &[0; 32]
            || self.target_account_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        self.request
            .validate_shape()
            .map_err(|_| RoomScopedControlShapeError::InvalidJoinRequest)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomTargetInviteCancellationAction {
    pub version: WireVersion,
    pub invite_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomTargetInviteCancellationAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.invite_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

closed_u16_registry!(
    /// Immutable product category, required in the signed identity preimage.
    SpaceKind {
        SPACE = 1,
        GROUP = 2,
    }
    error: RoomScopedControlShapeError = |code| RoomScopedControlShapeError::UnknownKind(code)
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupChannelSeeds {
    pub text_nonce: [u8; 32],
    pub voice_nonce: [u8; 32],
}

/// Immutable Space identity. Derived from the creator's account, device and
/// device generation plus a random nonce, so no other account can squat it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedGenesisIdBody {
    pub version: WireVersion,
    pub space_kind: SpaceKind,
    pub group_channels: Option<GroupChannelSeeds>,
    pub creator_account_id: AccountId,
    pub creator_device_id: DeviceId,
    pub creator_device_generation: u32,
    pub nonce: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupRestriction {
    StructureFixed,
    RolesFixed,
    SettingsInvalid,
    InviteRequired,
}

impl RoomScopedGenesisIdBody {
    /// Kind constraints only. Callers must validate signatures, dependencies and membership first.
    pub fn group_restriction(
        &self,
        operation: &SignedRoomScopedOperation,
        action: &DecodedRoomScopedControlAction,
    ) -> Option<GroupRestriction> {
        use DecodedRoomScopedControlAction as A;
        if self.space_kind != SpaceKind::GROUP {
            return None;
        }
        let body = &operation.unsigned.id_body;
        match action {
            A::ChannelCreated(created) => {
                let allowed = body.author_account_id == self.creator_account_id
                    && body.scope.channel_id.is_some_and(|channel| {
                        self.group_channel_type(body.scope.room_id, channel)
                            == Some(created.channel_type)
                    });
                (!allowed).then_some(GroupRestriction::StructureFixed)
            }
            // Preserve the existing ordinary founding self/everyone access sequence.
            A::ChannelAccessGranted(grant) => {
                let grantee_ok = match grant.grantee {
                    RoomChannelAccessGrantee::Member { account_id, .. } => {
                        account_id == self.creator_account_id && body.author_seq == 2
                    }
                    RoomChannelAccessGrantee::Everyone => body.author_seq == 3,
                    _ => false,
                };
                let allowed = body.author_account_id == self.creator_account_id
                    && grantee_ok
                    && grant.mode == RoomChannelAccessMode::READ_WRITE
                    && body.scope.channel_id.is_some_and(|channel| {
                        self.group_channel_type(body.scope.room_id, channel)
                            .is_some()
                    });
                (!allowed).then_some(GroupRestriction::StructureFixed)
            }
            A::ChannelUpdated(_)
            | A::ChannelArchived(_)
            | A::ChannelPlacementSet(_)
            | A::CategoryCreated(_)
            | A::CategoryUpdated(_)
            | A::CategoryArchived(_)
            | A::ChannelAccessRevoked(_)
            | A::ChannelPermissionOverrideSet(_) => Some(GroupRestriction::StructureFixed),
            A::RoleDefined(_)
            | A::RoleUpdated(_)
            | A::RoleDeleted(_)
            | A::RoleAssigned(_)
            | A::RoleUnassigned(_) => Some(GroupRestriction::RolesFixed),
            A::SpaceEveryonePermissionsSet(set) if !set.permissions.is_group_member_mask() => {
                Some(GroupRestriction::SettingsInvalid)
            }
            A::SpaceJoinPolicySet(set) if set.policy == RoomScopedJoinPolicy::OPEN => {
                Some(GroupRestriction::InviteRequired)
            }
            _ => None,
        }
    }

    pub fn group_channel_type(
        &self,
        room: RoomId,
        channel: RoomChannelId,
    ) -> Option<RoomChannelType> {
        let slots = self.group_channels?;
        for (nonce, kind) in [
            (slots.text_nonce, RoomChannelType::TEXT),
            (slots.voice_nonce, RoomChannelType::VOICE),
        ] {
            let body = RoomChannelIdBody {
                version: self.version,
                room_id: room,
                nonce,
            };
            if derive_room_channel_id(&body).ok() == Some(channel) {
                return Some(kind);
            }
        }
        None
    }
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        match (self.space_kind, self.group_channels) {
            (SpaceKind::SPACE, None) => {}
            (SpaceKind::GROUP, Some(slots))
                if slots.text_nonce != [0; 32]
                    && slots.voice_nonce != [0; 32]
                    && slots.text_nonce != slots.voice_nonce => {}
            _ => return Err(RoomScopedControlShapeError::InvalidGenesis),
        }
        if self.creator_account_id.as_bytes() == &[0; 32]
            || self.creator_device_id.as_bytes() == &[0; 32]
            || self.creator_device_generation == 0
            || self.nonce == [0; 32]
        {
            return Err(RoomScopedControlShapeError::InvalidGenesis);
        }
        Ok(())
    }
}

/// Domain-separated so the derived room ID cannot collide with the retired
/// unscoped room identity space (`hub.room-id.v1`, one of
/// [`crate::domains::RESERVED_DOMAINS`]).
pub fn derive_room_scoped_room_id(
    body: &RoomScopedGenesisIdBody,
) -> Result<RoomId, CanonicalWireError> {
    Ok(RoomId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomScopedRoomId.as_str(),
        &encode_canonical_body(body)?,
    )))
}

/// The Space's founding record. This payload alone proves only a well-formed
/// identity; its context checker binds it to the exact genesis operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceCreatedAction {
    pub version: WireVersion,
    pub kind: RoomSpaceCreatedKind,
    pub genesis: RoomScopedGenesisIdBody,
    pub name: RoomName,
    /// Owner-only actions (`appoint_admin`, `transfer_ownership`) have no bit
    /// in `RoomPermissions`, so this mask cannot misassign them.
    pub default_member_permissions: RoomPermissions,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceCreatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.kind.known()?;
        self.genesis.validate_shape()?;
        if self.genesis.space_kind == SpaceKind::GROUP
            && !self.default_member_permissions.is_group_member_mask()
        {
            return Err(RoomScopedControlShapeError::InvalidGenesis);
        }
        let name = self.name.as_str();
        if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
            return Err(RoomScopedControlShapeError::InvalidDisplayName);
        }
        Ok(())
    }
}

/// The channel's founding record; its context checker binds it to a fresh
/// channel-authority scope carrying no existing channel proof. Its
/// `channel_type` is the channel's for good: no other operation carries one.
/// `icon`, `None` for none, is the icon shown before its name, which a
/// [`RoomChannelUpdatedAction`] may change or clear.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelCreatedAction {
    pub version: WireVersion,
    pub kind: RoomChannelCreatedKind,
    pub channel_type: RoomChannelType,
    pub channel: RoomChannelIdBody,
    pub name: RoomChannelName,
    pub icon: Option<RoomIconId>,
    pub ext: OpaqueExtensions,
}

impl RoomChannelCreatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.kind.known()?;
        self.channel_type.known()?;
        RoomChannelIdBody::validate_shape(self.channel)
            .map_err(|_| RoomScopedControlShapeError::InvalidChannel)?;
        let name = self.name.as_str();
        if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
            return Err(RoomScopedControlShapeError::InvalidDisplayName);
        }
        if let Some(icon) = &self.icon {
            icon.validate_shape()?;
        }
        Ok(())
    }
}

/// A category's founding record (ADR 0055 plan slice S20). Lives in
/// `SPACE_GOVERNANCE`, not a scope of its own -- a category is Space-wide
/// organisation, not something that gates visibility the way a channel
/// does, so it needs no dedicated authority scope. `category` reuses the
/// existing `RoomCategoryIdBody`/`derive_room_category_id` (the pre-scoped
/// category system's own identity, `crates::room_category`) exactly as
/// `CHANNEL_CREATED` already reuses `RoomChannelIdBody`: both are `{version,
/// room_id, nonce}`, and a category identity has no reason to be derived
/// any differently than a channel identity is. `order_key` places the new
/// category among its Space siblings; see `hub_core::fractional_index` for
/// why a fractional key replaces the legacy category system's integer
/// position.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCategoryCreatedAction {
    pub version: WireVersion,
    pub kind: RoomCategoryCreatedKind,
    pub category: RoomCategoryIdBody,
    pub name: RoomChannelName,
    pub order_key: OrderKey,
    pub ext: OpaqueExtensions,
}

impl RoomCategoryCreatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.kind.known()?;
        RoomCategoryIdBody::validate_shape(self.category)
            .map_err(|_| RoomScopedControlShapeError::InvalidCategory)?;
        let name = self.name.as_str();
        if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
            return Err(RoomScopedControlShapeError::InvalidDisplayName);
        }
        self.order_key
            .validate_shape()
            .map_err(|_| RoomScopedControlShapeError::InvalidOrderKey)?;
        Ok(())
    }
}

/// Renames a category and/or moves it among its Space siblings (ADR 0055
/// plan slice S20). At least one of `name`/`order_key` must be present --
/// an update that changes nothing is not a meaningful operation -- and
/// unlike `CREATED` there is no id body to re-derive: `category_id` is an
/// opaque reference the reducer resolves against its own admitted state,
/// exactly as a channel access grant references a channel by id rather than
/// by a re-derivable body. Concurrent updates to the same category fold
/// deterministically by plain last-write overwrite in
/// `hub_room::reduce_scoped_space`'s own canonical operation order -- see
/// that reducer's module documentation and `ScopedSpaceCategory` for the
/// exact rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCategoryUpdatedAction {
    pub version: WireVersion,
    pub category_id: RoomCategoryId,
    pub name: Option<RoomChannelName>,
    pub order_key: Option<OrderKey>,
    pub ext: OpaqueExtensions,
}

impl RoomCategoryUpdatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.category_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if self.name.is_none() && self.order_key.is_none() {
            return Err(RoomScopedControlShapeError::EmptyCategoryUpdate);
        }
        if let Some(name) = &self.name {
            let name = name.as_str();
            if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
                return Err(RoomScopedControlShapeError::InvalidDisplayName);
            }
        }
        if let Some(order_key) = &self.order_key {
            order_key
                .validate_shape()
                .map_err(|_| RoomScopedControlShapeError::InvalidOrderKey)?;
        }
        Ok(())
    }
}

/// Archives a category (ADR 0055 plan slice S20). Terminal: nothing
/// resurrects an archived category, and archiving carries no effect on any
/// channel's placement (`hub_room::ScopedChannelPlacement` is untouched) --
/// a category disappearing from the active list must never make a channel
/// disappear too, so the reducer leaves every existing `CHANNEL_PLACEMENT_SET`
/// exactly as admitted and the read side treats a placement naming an
/// archived category as uncategorised.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCategoryArchivedAction {
    pub version: WireVersion,
    pub category_id: RoomCategoryId,
    pub ext: OpaqueExtensions,
}

impl RoomCategoryArchivedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.category_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Sets which category a channel sits in and where in that category's
/// order (ADR 0055 plan slice S20). Lives in the channel's own
/// `CHANNEL_AUTHORITY` scope beside `CHANNEL_CREATED`, not in
/// `SPACE_GOVERNANCE` where the category lifecycle actions live: a
/// channel's placement is part of that channel's own authority, so a
/// channel nobody may see (no channel-authority visibility) never leaks
/// its existence or placement through the Space-wide scope. `category_id`
/// absent means uncategorised; naming a category that is unknown locally or
/// has been archived is deliberately **not** checked here (see
/// `hub_room`'s `authorize_channel_placement_set` for the full reasoning)
/// -- this action is admitted whenever its own channel exists and the
/// author holds `manage_channels`, and the read side is responsible for
/// treating a dangling or archived category reference as uncategorised, so
/// a channel's visibility never depends on unrelated Space-governance
/// timing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelPlacementSetAction {
    pub version: WireVersion,
    pub category_id: Option<RoomCategoryId>,
    pub order_key: OrderKey,
    pub ext: OpaqueExtensions,
}

impl RoomChannelPlacementSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self
            .category_id
            .is_some_and(|category_id| category_id.as_bytes() == &[0; 32])
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        self.order_key
            .validate_shape()
            .map_err(|_| RoomScopedControlShapeError::InvalidOrderKey)?;
        Ok(())
    }
}

/// Announces which channel epoch key is now current and why. The enclosing
/// scoped operation supplies room, channel and issuer proof; this payload
/// carries no key material -- only the metadata every replica needs to agree
/// on the current epoch (ADR 0055 owner decision 20) and, since ADR 0055
/// plan slice S46a (decision 95), a commitment to the key itself
/// (`hub_crypto::derive_channel_epoch_key_commitment`: BLAKE3 derive-key
/// `hub.channel-epoch-key-commitment.v1` over the epoch id and the key), so a
/// reader keeps a sealed key only when it matches. Its context checker binds
/// it to the exact issuer and, when a previous epoch is named, checks that
/// the named epoch strictly increases.
///
/// P-KEY-BUNDLE: an epoch of a Space's everyone-readable channels names the
/// Space's key line ([`derive_space_key_line_id`]) where an epoch of one
/// channel names that channel, and its region may commit to the epoch's
/// history key and the key bundle its readers fetch their keys from
/// ([`ChannelKeyEpochExtensions`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelKeyEpochAnnouncementAction {
    pub version: WireVersion,
    pub epoch: ChannelKeyEpochIdBody,
    pub reason: ChannelKeyEpochReasonKind,
    pub previous_epoch_id: Option<ChannelKeyEpochId>,
    pub key_commitment: [u8; 32],
    pub ext: ChannelKeyEpochExtensions,
}

/// One epoch's history (P-SPACE-SCALE R-SPACE-1 C): a commitment to the
/// epoch's history key, and the link that key opens to the previous epoch's
/// key and history key, absent when the announcer held neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelKeyHistory {
    pub key_commitment: [u8; 32],
    pub link: Option<ChannelKeyHistoryLink>,
}

/// What a key bundle announcement commits to (P-KEY-BUNDLE section 2): the
/// hash of the bundle's header, which names every chunk's hash, the bundle's
/// whole length in bytes and its chunk count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelKeyBundleCommitment {
    pub hash: [u8; 32],
    pub bytes: u32,
    pub chunks: u16,
}

extensions! {
    /// A channel key epoch announcement's extension region (P-KEY-BUNDLE).
    /// Both fields are ignorable: a reader that skips them holds no key of
    /// the epoch, so it can neither read nor write under it, and fails
    /// closed.
    pub struct ChannelKeyEpochExtensions {
        /// The epoch's history key commitment and link.
        2 => history: ChannelKeyHistory,
        /// The key bundle the epoch's readers fetch their keys from.
        4 => key_bundle: ChannelKeyBundleCommitment,
    }
}

/// The reserved line id of `room_id`'s everyone-readable channels
/// (P-KEY-BUNDLE section 1), named by their epochs in place of a channel:
/// BLAKE3 derive-key `hub.space-key-line.v1` over the room id.
#[must_use]
pub fn derive_space_key_line_id(room_id: RoomId) -> RoomChannelId {
    RoomChannelId::from_bytes(blake3::derive_key(
        IdentifierDomain::SpaceKeyLine.as_str(),
        room_id.as_bytes(),
    ))
}

impl ChannelKeyEpochAnnouncementAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.reason.known()?;
        self.epoch
            .validate_shape()
            .map_err(|_| RoomScopedControlShapeError::InvalidChannelKeyEpoch)?;
        if self.key_commitment == [0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if let Some(history) = &self.ext.history
            && (history.key_commitment == [0; 32]
                || history.link.is_some_and(|link| {
                    link.as_bytes() == &[0; crate::wire::ChannelKeyHistoryLink::BYTE_LEN]
                }))
        {
            return Err(RoomScopedControlShapeError::InvalidChannelKeyEpoch);
        }
        if let Some(bundle) = &self.ext.key_bundle
            && (bundle.hash == [0; 32]
                || bundle.bytes == 0
                || bundle.chunks == 0
                || usize::from(bundle.chunks) > MAX_KEY_BUNDLE_CHUNKS)
        {
            return Err(RoomScopedControlShapeError::InvalidChannelKeyEpoch);
        }
        match (self.reason, self.previous_epoch_id) {
            (ChannelKeyEpochReasonKind::INITIAL, None) => {}
            (
                ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED | ChannelKeyEpochReasonKind::ROTATED,
                Some(id),
            ) if id.as_bytes() != &[0; 32] => {}
            _ => return Err(RoomScopedControlShapeError::InvalidEpochReason),
        }
        Ok(())
    }
}

/// Fresh random per-avatar content-encryption key (ADR 0055 plan slice S24a,
/// owner decision 22). It travels in the clear inside the signed
/// `SPACE_AVATAR_SET` governance action -- every current member, and an
/// invitee during its join exchange, sees the operation and therefore this
/// key -- so the ciphertext blob alone reveals nothing to anyone else. The
/// blob itself is still served only on a session permit, like an
/// attachment's. `Debug` is redacted defensively even though the key is not
/// secret beyond scope visibility, matching every other key type in this
/// codebase.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomScopedSpaceAvatarKey([u8; 32]);

impl RoomScopedSpaceAvatarKey {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for RoomScopedSpaceAvatarKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RoomScopedSpaceAvatarKey([REDACTED])")
    }
}

/// Members-only Space avatar image (ADR 0055 plan slice S24a, owner decision
/// 22). Only its ciphertext is ever stored or transferred as a blob; the
/// plaintext legacy image reference and the key that opens it travel solely
/// inside the signed `SPACE_AVATAR_SET` governance action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSpaceAvatar {
    pub version: WireVersion,
    pub image: RoomAvatarContentRef,
    pub content_key: RoomScopedSpaceAvatarKey,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
}

impl RoomScopedSpaceAvatar {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.image
            .validate_shape()
            .map_err(|_| RoomScopedControlShapeError::InvalidSpaceAvatarImage)?;
        if self.content_key.as_bytes() == &[0; 32]
            || self.ciphertext_blob_hash.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        // Exact ciphertext size the content container produces for this many
        // plaintext bytes: fixed header/manifest prefix, the plaintext
        // itself, and one AEAD tag per chunk. Re-derived from the same
        // constants/functions the container itself uses, rather than
        // restated as a bare number, so it can never drift from them.
        let chunk_count = content_chunk_count(u64::from(self.image.encoded_bytes))
            .map_err(|_| RoomScopedControlShapeError::InvalidCiphertextSize)?;
        let expected_ciphertext_bytes = chunk_count
            .checked_mul(CONTENT_AEAD_TAG_BYTES as u64)
            .and_then(|tags| tags.checked_add(u64::from(self.image.encoded_bytes)))
            .and_then(|value| value.checked_add(CONTENT_CONTAINER_PREFIX_BYTES as u64))
            .ok_or(RoomScopedControlShapeError::InvalidCiphertextSize)?;
        if self.ciphertext_bytes != expected_ciphertext_bytes {
            return Err(RoomScopedControlShapeError::InvalidCiphertextSize);
        }
        Ok(())
    }
}

/// Sets or clears the members-only Space avatar (ADR 0055 plan slice S24a,
/// owner decision 22). A `None` avatar is an ordinary overwrite to "no
/// avatar", folded by the same plain-overwrite rule [`RoomCategoryUpdatedAction`]
/// already uses for concurrent Space-governance writes -- see
/// `hub_room::scoped_space`'s reducer for the exact fold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceAvatarSetAction {
    pub version: WireVersion,
    pub avatar: Option<RoomScopedSpaceAvatar>,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceAvatarSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if let Some(avatar) = &self.avatar {
            avatar.validate_shape()?;
        }
        Ok(())
    }
}

/// Sets the Space's join policy: how a non-member becomes a member (ADR 0055
/// plan slice S25a, owner decision 23). A Space reads as `INVITE_ONLY` until
/// its first `SPACE_JOIN_POLICY_SET` is admitted -- see
/// `hub_room::scoped_space::ScopedSpaceState::join_policy` -- so this action
/// has no "unset" representation of its own to carry or validate: every
/// [`RoomScopedJoinPolicy`] value is already a complete, valid policy.
/// Concurrent sets fold last-write-wins in the reducer's canonical operation
/// order, the same plain-overwrite rule [`RoomSpaceAvatarSetAction`] already
/// uses for concurrent Space-governance writes -- see
/// `hub_room::scoped_space`'s reducer for the exact fold. This slice (S25a)
/// defines and reduces the policy value only; the join link, request intake
/// and approval that give `APPROVAL`/`OPEN` their actual effect are S25b.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceJoinPolicySetAction {
    pub version: WireVersion,
    pub policy: RoomScopedJoinPolicy,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceJoinPolicySetAction {
    /// Every [`RoomScopedJoinPolicy`] value this build knows is already a
    /// complete, valid policy; one it does not know is unknown.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.policy.known()?;
        Ok(())
    }
}

/// Sets the history a member who joins the Space reads (ADR 0055 plan slice
/// S35): every channel's retained history (`ALL_RETAINED`, what a Space
/// reads as until its first `SPACE_HISTORY_POLICY_SET` is admitted -- see
/// `hub_room::scoped_space::ScopedSpaceState::history_policy`) or only what
/// follows its join (`FROM_GRANT`). A join reads the policy in its own
/// acceptance's causal past, never whichever is current when it is judged,
/// and a private channel's grant carries its own
/// [`RoomChannelAccessGrantedAction::history`] instead. Concurrent sets fold
/// like [`RoomSpaceJoinPolicySetAction`]'s: a plain overwrite in the
/// reducer's canonical operation order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceHistoryPolicySetAction {
    pub version: WireVersion,
    pub history: RoomHistoryEntitlement,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceHistoryPolicySetAction {
    /// Every [`RoomHistoryEntitlement`] value this build knows is already a
    /// complete, valid policy, as [`RoomSpaceJoinPolicySetAction::validate_shape`]
    /// explains for its own code.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if !self.history.is_known() {
            return Err(RoomScopedControlShapeError::UnknownKind(
                self.history.code(),
            ));
        }
        Ok(())
    }
}

/// Renames a channel and/or sets its topic and/or its icon (ADR 0055 plan
/// slice S41a), in the channel's own
/// `CHANNEL_AUTHORITY` scope, so only its readers ever learn any of them. At
/// least one field is present. A present name is a display name bounded like
/// the channel's own; a present empty topic clears the topic, and a nonempty
/// one is free of surrounding whitespace and of every control character but
/// the line feed; a present icon is the new one, `Some(None)` clearing it.
/// Each field folds by plain overwrite in the reducer's canonical operation
/// order, the rule [`RoomCategoryUpdatedAction`] already follows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelUpdatedAction {
    pub version: WireVersion,
    pub name: Option<RoomChannelName>,
    pub topic: Option<RoomChannelTopic>,
    pub icon: Option<Option<RoomIconId>>,
    pub ext: OpaqueExtensions,
}

impl RoomChannelUpdatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.name.is_none() && self.topic.is_none() && self.icon.is_none() {
            return Err(RoomScopedControlShapeError::EmptyChannelUpdate);
        }
        if let Some(Some(icon)) = &self.icon {
            icon.validate_shape()?;
        }
        if let Some(name) = &self.name {
            let name = name.as_str();
            if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
                return Err(RoomScopedControlShapeError::InvalidDisplayName);
            }
        }
        if let Some(topic) = &self.topic {
            let topic = topic.as_str();
            let forbidden = |character: char| character.is_control() && character != '\n';
            if topic.trim() != topic || topic.chars().any(forbidden) {
                return Err(RoomScopedControlShapeError::InvalidChannelTopic);
            }
        }
        Ok(())
    }
}

/// Deletes a channel for everyone (ADR 0055 plan slice S41a): terminal, with
/// no restore, like [`RoomCategoryArchivedAction`]. It carries nothing but
/// its version: the enclosing `CHANNEL_AUTHORITY` scope names the channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelArchivedAction {
    pub version: WireVersion,
    pub ext: OpaqueExtensions,
}

impl RoomChannelArchivedAction {
    /// A version alone has nothing further to reject.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        Ok(())
    }
}

/// Space metadata updates in SPACE_GOVERNANCE. Name and description are independently
/// optional core values; at least one must be present. Empty description clears it.
/// EDIT_INFO or MANAGE_SPACE authorizes metadata, never other management actions.
pub const GROUP_DESCRIPTION_BYTES: usize = 1024;
pub type RoomDescription = BoundedString<GROUP_DESCRIPTION_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceUpdatedAction {
    pub version: WireVersion,
    pub name: Option<RoomName>,
    pub description: Option<RoomDescription>,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceUpdatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.name.is_none() && self.description.is_none() {
            return Err(RoomScopedControlShapeError::InvalidDisplayName);
        }
        if let Some(name) = &self.name {
            let name = name.as_str();
            if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
                return Err(RoomScopedControlShapeError::InvalidDisplayName);
            }
        }
        if let Some(description) = &self.description {
            let text = description.as_str();
            if text.trim() != text || text.chars().any(|c| c.is_control() && c != '\n') {
                return Err(RoomScopedControlShapeError::InvalidDisplayName);
            }
        }
        Ok(())
    }
}

/// Deletes the Space for everyone (ADR 0055 plan slice S41a): owner-only and
/// terminal. It carries nothing but its version: the enclosing
/// `SPACE_GOVERNANCE` scope names the Space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceArchivedAction {
    pub version: WireVersion,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceArchivedAction {
    /// A version alone has nothing further to reject.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        Ok(())
    }
}

/// Pins a message of its own channel (ADR 0055 plan slice S41a), in that
/// channel's `CHANNEL_AUTHORITY` scope: the enclosing operation's id names
/// the pin, which a [`RoomMessageUnpinnedAction`] names to end it.
/// `message_create_operation_id` names the message's `MESSAGE_CREATED`,
/// which governance cannot read and so never resolves; the read side does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMessagePinnedAction {
    pub version: WireVersion,
    pub message_create_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomMessagePinnedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.message_create_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Ends one pin of its own channel (ADR 0055 plan slice S41a), naming the
/// `MESSAGE_PINNED` it saw; a pin concurrent with it stays.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMessageUnpinnedAction {
    pub version: WireVersion,
    pub pin_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomMessageUnpinnedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.pin_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// One entry of the Space's word filter (test round 1, T34): its text, how
/// it matches -- a whole word, or a word's start (`PREFIX`, shown as
/// `salak*`, for suffixed forms) -- and what a match does. The text is
/// nonempty, free of surrounding whitespace, control characters and `*`, and
/// holds a letter or a digit. How a reader normalizes and matches it is the
/// reader's: every honest one does it the same way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomWordFilterEntry {
    pub text: BoundedString<ROOM_WORD_FILTER_ENTRY_BYTES>,
    pub match_mode: RoomWordFilterMatch,
    pub action: RoomWordFilterAction,
}

impl RoomWordFilterEntry {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.match_mode.known()?;
        self.action.known()?;
        let text = self.text.as_str();
        let forbidden = |character: char| character.is_control() || character == '*';
        if text.trim() != text
            || text.chars().any(forbidden)
            || !text.chars().any(char::is_alphanumeric)
        {
            return Err(RoomScopedControlShapeError::InvalidWordFilterEntry);
        }
        Ok(())
    }
}

/// One built-in word list a Space's word filter switches on (test round 1,
/// T34 and T37), and what a match of its words does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomWordFilterPreset {
    pub list: RoomWordFilterPresetList,
    pub action: RoomWordFilterAction,
}

/// Sets the Space's word filter settings (test round 1, T34), in
/// `SPACE_GOVERNANCE`: the built-in lists it switches on, strictly ascending
/// by list code so each at most once, and for how many days, 1 to
/// [`ROOM_WORD_FILTER_MAX_HOLD_DAYS`], a message it holds waits for review
/// before it is gone. The entries travel apart, a page at a time
/// ([`RoomWordFilterEntriesSetAction`]). The current record wins as every
/// Space setting's does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomWordFilterSetAction {
    pub version: WireVersion,
    pub presets: BoundedVec<RoomWordFilterPreset, ROOM_WORD_FILTER_PRESETS>,
    pub hold_days: u8,
    pub ext: OpaqueExtensions,
}

impl RoomWordFilterSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        let presets = self.presets.as_slice();
        for preset in presets {
            preset.list.known()?;
            preset.action.known()?;
        }
        if presets
            .windows(2)
            .any(|pair| pair[0].list.code() >= pair[1].list.code())
        {
            return Err(RoomScopedControlShapeError::InvalidWordFilterPresets);
        }
        if !(1..=ROOM_WORD_FILTER_MAX_HOLD_DAYS).contains(&self.hold_days) {
            return Err(RoomScopedControlShapeError::InvalidWordFilterHoldDays);
        }
        Ok(())
    }
}

/// Replaces one page of the Space's word-filter entries (test round 1, T34),
/// in `SPACE_GOVERNANCE`: page `page`, below [`ROOM_WORD_FILTER_PAGES`], and
/// its at most [`ROOM_WORD_FILTER_PAGE_ENTRIES`] entries, an empty page
/// clearing it. The filter's entries are every page's current record's, in
/// page order; each page is its own subject, so one control body never has
/// to hold all 1,000.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomWordFilterEntriesSetAction {
    pub version: WireVersion,
    pub page: u8,
    pub entries: BoundedVec<RoomWordFilterEntry, ROOM_WORD_FILTER_PAGE_ENTRIES>,
    pub ext: OpaqueExtensions,
}

impl RoomWordFilterEntriesSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if usize::from(self.page) >= ROOM_WORD_FILTER_PAGES {
            return Err(RoomScopedControlShapeError::InvalidWordFilterPage);
        }
        for entry in self.entries.as_slice() {
            entry.validate_shape()?;
        }
        Ok(())
    }
}

/// A semantic checkpoint of the governance scope it is written in
/// (P-SPACE-CHECKPOINTS section 2): its record's causal past there is the
/// covered set, and it commits to the covered frontier -- every chain with
/// its highest covered sequence --, the current-state rows as the fold
/// computes them at that frontier, and the stubs of the covered records a
/// device may prune, each by its count and its
/// [`crate::governance_checkpoint`] root. `previous` names the checkpoint it
/// follows. Its size is fixed whatever the scope's size: the lists travel
/// as pages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomGovernanceCheckpointAction {
    pub version: WireVersion,
    pub previous: Option<RoomOperationId>,
    pub covered_chains: u32,
    pub covered_root: [u8; 32],
    pub state_rows: u32,
    pub state_root: [u8; 32],
    pub stub_count: u32,
    pub stub_root: [u8; 32],
    pub ext: OpaqueExtensions,
}

impl RoomGovernanceCheckpointAction {
    /// The previous checkpoint is nonzero, and a checkpoint covers a chain
    /// and holds a row: the scope's genesis at least.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self
            .previous
            .is_some_and(|previous| previous.as_bytes() == &[0; 32])
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if self.covered_chains == 0 || self.state_rows == 0 {
            return Err(RoomScopedControlShapeError::EmptyCheckpoint);
        }
        Ok(())
    }
}

/// Approves one revision of a message of its own channel that the word
/// filter holds for review (test round 1, T34), in that channel's
/// `CHANNEL_AUTHORITY` scope: `revision_operation_id` names the message's
/// `MESSAGE_CREATED`, or the `MESSAGE_EDITED` whose text is current, so an
/// edit after the approval is judged again. Governance cannot read the
/// message and never resolves it; the read side does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMessageApprovedAction {
    pub version: WireVersion,
    pub revision_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomMessageApprovedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.revision_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// A role name is a display name bounded like a channel's: nonempty, free of
/// surrounding whitespace and control characters. Naming a role "Admin"
/// grants nothing of the system Admin class (ADR 0055 plan section 2.4).
fn validate_role_name(name: &RoomChannelName) -> Result<(), RoomScopedControlShapeError> {
    let name = name.as_str();
    if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err(RoomScopedControlShapeError::InvalidDisplayName);
    }
    Ok(())
}

/// A role's colour: an RGB value `0xRRGGBB`, so at most
/// [`RoomRoleColor::MAX_RGB`]. A wire-decoded colour may carry any `u32`;
/// its containing action's shape validation rejects one past the bound, as
/// [`OrderKey::validate_shape`] is checked by its containing action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomRoleColor(u32);

impl RoomRoleColor {
    /// White, the largest RGB value.
    pub const MAX_RGB: u32 = 0x00FF_FFFF;

    /// Wraps `rgb`, refused past [`Self::MAX_RGB`].
    pub fn new(rgb: u32) -> Result<Self, RoomScopedControlShapeError> {
        let color = Self(rgb);
        color.validate_shape()?;
        Ok(color)
    }

    /// The colour as `0xRRGGBB`.
    #[must_use]
    pub const fn rgb(self) -> u32 {
        self.0
    }

    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.0 > Self::MAX_RGB {
            return Err(RoomScopedControlShapeError::InvalidRoleColor);
        }
        Ok(())
    }
}

/// The id of an icon of the app's built-in set (test round 1, T10): a
/// role's badge or a channel's icon. Kebab-case ASCII -- words of lowercase
/// letters and digits joined by single hyphens -- of 1 to
/// [`ROOM_ICON_ID_BYTES`] bytes. The id names an icon and nothing else: a
/// client that does not know it shows none. A wire-decoded id is held to the
/// length bound by its `BoundedString`, and to the rest by its containing
/// action's shape validation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomIconId(BoundedString<ROOM_ICON_ID_BYTES>);

impl RoomIconId {
    /// Wraps `id`, refused unless it is a kebab-case ASCII id within the
    /// bound.
    pub fn new(id: String) -> Result<Self, RoomScopedControlShapeError> {
        let icon =
            Self(BoundedString::new(id).map_err(|_| RoomScopedControlShapeError::InvalidIconId)?);
        icon.validate_shape()?;
        Ok(icon)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        let kebab = self.0.as_str().split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        });
        if !kebab {
            return Err(RoomScopedControlShapeError::InvalidIconId);
        }
        Ok(())
    }
}

/// A role's look beside its name (test round 1, T10): its colour and badge,
/// each `None` for the default, both checked when present.
fn validate_role_look(
    color: Option<&RoomRoleColor>,
    badge: Option<&RoomIconId>,
) -> Result<(), RoomScopedControlShapeError> {
    if let Some(color) = color {
        color.validate_shape()?;
    }
    if let Some(badge) = badge {
        badge.validate_shape()?;
    }
    Ok(())
}

/// Defines a Space role (ADR 0055 plan slice S33a, owner decision 30): its
/// display name, the permission mask it gives every holder, and its look --
/// the colour and badge its holders' names show, each optional, and whether
/// the member list shows its holders as a group of their own (`hoist`). The
/// role's id is this operation's own id, so the payload carries none. The
/// mask is a [`RoomPermissions`], which has no bit for the owner-only
/// `appoint_admin` and `transfer_ownership`, so no role can carry them.
/// Whether its author may put these bits into a role is the reducer's
/// decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRoleDefinedAction {
    pub version: WireVersion,
    pub name: RoomChannelName,
    pub permissions: RoomPermissions,
    pub color: Option<RoomRoleColor>,
    pub badge: Option<RoomIconId>,
    pub hoist: bool,
    pub ext: OpaqueExtensions,
}

impl RoomRoleDefinedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        validate_role_name(&self.name)?;
        validate_role_look(self.color.as_ref(), self.badge.as_ref())
    }
}

/// Replaces a role's name, mask and look (ADR 0055 plan slice S33a, owner
/// decision 30). An update carries all of them in full, a `None` colour or
/// badge clearing it: of two concurrent updates of one role, neither
/// covering the other, the masks intersect and the name and look of the one
/// with the greatest `(created_at_ms, operation_id)` win, so a partial
/// update would have no single meaning.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRoleUpdatedAction {
    pub version: WireVersion,
    /// The role's `ROLE_DEFINED` operation.
    pub role_id: RoomOperationId,
    pub name: RoomChannelName,
    pub permissions: RoomPermissions,
    pub color: Option<RoomRoleColor>,
    pub badge: Option<RoomIconId>,
    pub hoist: bool,
    pub ext: OpaqueExtensions,
}

impl RoomRoleUpdatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.role_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        validate_role_name(&self.name)?;
        validate_role_look(self.color.as_ref(), self.badge.as_ref())
    }
}

/// Deletes a role (ADR 0055 plan slice S33a, owner decision 30): terminal,
/// ending every assignment of it, and an assignment concurrent with the
/// deletion has no effect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRoleDeletedAction {
    pub version: WireVersion,
    pub role_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomRoleDeletedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.role_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Assigns a role to one membership incarnation of its subject (ADR 0055
/// plan slice S33a, owner decision 30): the subject's `TARGET_INVITE_ACCEPTED`
/// operation, as a channel access grant names it. The assignment ends with
/// that incarnation, so a rejoin needs a new one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRoleAssignedAction {
    pub version: WireVersion,
    pub role_id: RoomOperationId,
    pub subject_account_id: AccountId,
    pub subject_membership_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomRoleAssignedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.role_id.as_bytes() == &[0; 32]
            || self.subject_account_id.as_bytes() == &[0; 32]
            || self.subject_membership_operation_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Removes a role from its subject (ADR 0055 plan slice S33a, owner decision
/// 30), naming the assignment it saw. It ends every assignment of that role
/// to that subject it does not causally precede, so an assignment concurrent
/// with it has no effect and only a later one, which follows it, stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRoleUnassignedAction {
    pub version: WireVersion,
    pub assignment_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomRoleUnassignedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.assignment_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Makes one membership incarnation of its subject a system Admin (ADR 0055
/// plan slice S33a, owner decision 30): every assignable permission and
/// every channel's retained history. Owner-only; the appointment ends with
/// the incarnation it names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomAdminAppointedAction {
    pub version: WireVersion,
    pub subject_account_id: AccountId,
    pub subject_membership_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomAdminAppointedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.subject_account_id.as_bytes() == &[0; 32]
            || self.subject_membership_operation_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Ends an Admin appointment (ADR 0055 plan slice S33a, owner decision 30),
/// naming the appointment it saw; like [`RoomRoleUnassignedAction`] it ends
/// every appointment of that subject it does not causally precede.
/// Owner-only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomAdminRemovedAction {
    pub version: WireVersion,
    pub appointment_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomAdminRemovedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.appointment_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Hands the Space's ownership to another member (ADR 0055 plan slice S38):
/// the account that becomes its owner and the membership incarnation that
/// makes it a member -- its `TARGET_INVITE_ACCEPTED`, or the Space genesis
/// when the founder takes the Space back. Only the current owner transfers,
/// never to itself, and it stays a member. The enclosing operation's id
/// names the new owner's ownership, which the new owner's records name as
/// their authority and a later transfer by it names in turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOwnershipTransferredAction {
    pub version: WireVersion,
    pub new_owner_account_id: AccountId,
    pub new_owner_membership_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomOwnershipTransferredAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.new_owner_account_id.as_bytes() == &[0; 32]
            || self.new_owner_membership_operation_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// A member's hosted mailbox route (plan milestone M07, `docs/mvp-plan.md`
/// 3.5): the mailbox server that hosts its inbox, that inbox, and the Space
/// intake secret it registered there, which other members present to enqueue
/// Space mailbox entries for it. Lives in `SPACE_GOVERNANCE`, which every
/// member and no one else reads. It names no subject: the enclosing
/// operation's author is the member it routes to, so a member only ever
/// authors its own route. Which of a member's routes is current is the
/// reducer's rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceMailboxRouteAction {
    pub version: WireVersion,
    pub mailbox_endpoint_id: IrohEndpointId,
    pub inbox_id: MailboxInboxId,
    pub intake_secret: SpaceMailboxIntakeSecret,
    pub ext: OpaqueExtensions,
}

impl SpaceMailboxRouteAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.mailbox_endpoint_id.as_bytes() == &[0; 32]
            || self.inbox_id.as_bytes() == &[0; 32]
            || self.intake_secret.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

extensions! {
    /// A governance action's extension region (P-SPACE-AUTHZ sections 1 and
    /// 6). It ends the governance record, so it is the record's own.
    pub struct RoomScopedControlExtensions {
        /// Critical: a loss that states no records in channels, and takes
        /// from an operation exactly when it lies in that operation's
        /// anchor's causal past. Only a role update, deletion or
        /// unassignment, an Admin removal, a channel access revocation, an
        /// ownership transfer and a leave carry it.
        1 => statement_free: (),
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
    RevocationCutoff(RoomRevocationCutoffAction),
    ChannelAccessGranted(RoomChannelAccessGrantedAction),
    TargetInviteCreated(RoomTargetInviteAction),
    TargetInviteAccepted(RoomTargetInviteAcceptanceAction),
    TargetInviteCancelled(RoomTargetInviteCancellationAction),
    SpaceCreated(RoomSpaceCreatedAction),
    ChannelCreated(RoomChannelCreatedAction),
    ChannelKeyEpoch(ChannelKeyEpochAnnouncementAction),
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
    SpaceMailboxRoute(SpaceMailboxRouteAction),
    SpaceHistoryPolicySet(RoomSpaceHistoryPolicySetAction),
    ChannelUpdated(RoomChannelUpdatedAction),
    ChannelArchived(RoomChannelArchivedAction),
    SpaceUpdated(RoomSpaceUpdatedAction),
    SpaceArchived(RoomSpaceArchivedAction),
    MessagePinned(RoomMessagePinnedAction),
    MessageUnpinned(RoomMessageUnpinnedAction),
    DeviceRevoked(RoomDeviceRevokedAction),
    OwnershipTransferred(RoomOwnershipTransferredAction),
    WordFilterSet(RoomWordFilterSetAction),
    WordFilterEntriesSet(RoomWordFilterEntriesSetAction),
    MessageApproved(RoomMessageApprovedAction),
    GovernanceCheckpoint(RoomGovernanceCheckpointAction),
    SpaceEveryonePermissionsSet(RoomSpaceEveryonePermissionsSetAction),
    ChannelPermissionOverrideSet(RoomChannelPermissionOverrideSetAction),
    MemberPurged(RoomMemberPurgedAction),
    ContentPruned(RoomContentPrunedAction),
    ChannelSlowModeSet(RoomChannelSlowModeSetAction),
    NewMemberWaitSet(RoomNewMemberWaitSetAction),
    JoinLinkCreated(RoomJoinLinkCreatedAction),
    JoinLinkRevoked(RoomJoinLinkRevokedAction),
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
    /// A kick or a leave names a nonzero membership incarnation, a ban none;
    /// the chain cutoffs are shape-valid and strictly ascending. Whether a
    /// Space-scope denial names a writer lane is a partition question
    /// [`decode_room_scoped_control_action`] answers, not a shape one.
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
        validate_chain_cutoffs(&self.cutoffs)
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

impl RoomDeviceRevokedAction {
    /// Every identifier is nonzero and the generation too; the cutoffs are
    /// shape-valid, and each names the revoked device's own chain in the
    /// enclosing scope -- no other device, generation or writer lane -- so a
    /// strictly ascending list holds at most one.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.subject_account_id.as_bytes() == &[0; 32]
            || self.device_id.as_bytes() == &[0; 32]
            || self.device_generation == 0
            || self.revoking_manifest_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        validate_chain_cutoffs(&self.cutoffs)?;
        let own_chain = (None, self.device_id, self.device_generation);
        if self
            .cutoffs
            .as_slice()
            .iter()
            .any(|cutoff| cutoff.chain() != own_chain)
        {
            return Err(RoomScopedControlShapeError::InvalidChainCutoffs);
        }
        Ok(())
    }
}

impl RoomRevocationCutoffAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.revocation_id.as_bytes() == &[0; 32]
            || self.subject_account_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        validate_chain_cutoffs(&self.cutoffs)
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
    pub fn revocation_cutoff(
        body: &RoomRevocationCutoffAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::REVOCATION_CUTOFF, body)
    }
    pub fn space_created(body: &RoomSpaceCreatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_CREATED, body)
    }
    pub fn channel_created(body: &RoomChannelCreatedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::CHANNEL_CREATED, body)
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
    pub fn space_mailbox_route(body: &SpaceMailboxRouteAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::SPACE_MAILBOX_ROUTE, body)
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
    pub fn device_revoked(body: &RoomDeviceRevokedAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::DEVICE_REVOKED, body)
    }
    pub fn ownership_transferred(
        body: &RoomOwnershipTransferredAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::OWNERSHIP_TRANSFERRED, body)
    }
    pub fn word_filter_set(body: &RoomWordFilterSetAction) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::WORD_FILTER_SET, body)
    }
    pub fn word_filter_entries_set(
        body: &RoomWordFilterEntriesSetAction,
    ) -> Result<Self, CanonicalWireError> {
        Self::encode(RoomScopedControlKind::WORD_FILTER_ENTRIES_SET, body)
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

    /// This loss as one that states no records in channels (P-SPACE-AUTHZ
    /// section 6); refused at encoding for an action that is no such loss.
    #[must_use]
    pub fn statement_free(mut self) -> Self {
        self.ext.statement_free = Some(());
        self
    }

    /// This record as written under `anchor` (P-SPACE-AUTHZ section 1).
    #[must_use]
    pub fn anchored(mut self, anchor: RoomScopedAnchor) -> Self {
        self.ext.anchor = Some(anchor);
        self
    }

    /// Whether the action is a loss that states no records in channels.
    #[must_use]
    pub fn is_statement_free(&self) -> bool {
        self.ext.statement_free.is_some()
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
            RoomScopedControlKind::REVOCATION_CUTOFF => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::RevocationCutoff),
            RoomScopedControlKind::CHANNEL_ACCESS_GRANTED => {
                decode_canonical_body(self.body.as_slice())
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
            RoomScopedControlKind::CHANNEL_KEY_EPOCH => decode_canonical_body(self.body.as_slice())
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
            RoomScopedControlKind::SPACE_MAILBOX_ROUTE => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::SpaceMailboxRoute)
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
            RoomScopedControlKind::DEVICE_REVOKED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::DeviceRevoked),
            RoomScopedControlKind::OWNERSHIP_TRANSFERRED => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::OwnershipTransferred)
            }
            RoomScopedControlKind::WORD_FILTER_SET => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::WordFilterSet),
            RoomScopedControlKind::WORD_FILTER_ENTRIES_SET => {
                decode_canonical_body(self.body.as_slice())
                    .map(DecodedRoomScopedControlAction::WordFilterEntriesSet)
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
            RoomScopedControlKind::MEMBER_PURGED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::MemberPurged),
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
            RoomScopedControlKind::JOIN_LINK_CREATED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::JoinLinkCreated),
            RoomScopedControlKind::JOIN_LINK_REVOKED => decode_canonical_body(self.body.as_slice())
                .map(DecodedRoomScopedControlAction::JoinLinkRevoked),
            kind => Err(CanonicalWireError::Unknown(UnknownPart::Kind(kind.code()))),
        }
    }
}

/// Does not verify the device signature, issuer permission, referenced grant,
/// observed-ban causality, chain cutoffs against history, current effective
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
    let decoded = record.decode_action()?;
    let public = operation.scope.kind == RoomScopeKind::SPACE_GOVERNANCE;
    let channel_scope = operation.scope.kind == RoomScopeKind::CHANNEL_AUTHORITY;
    let channel = channel_scope && operation.authority.channel_proof.is_some();
    let allowed = match &decoded {
        // A denial ends a Space membership and lives in the Space scope only,
        // naming no writer lane: its cutoffs cover only the subject's own
        // Space-scope chains (ADR 0055 owner decision 28), and every channel's
        // lanes travel in that channel's own record. A channel's own access
        // ends through CHANNEL_ACCESS_REVOKED (plan slice S34c).
        DecodedRoomScopedControlAction::Denial(body) => {
            let space_chains_only = body
                .cutoffs
                .as_slice()
                .iter()
                .all(|cutoff| cutoff.writer_membership_operation_id.is_none());
            public && space_chains_only
        }
        DecodedRoomScopedControlAction::ObservedUnban(_) => public,
        DecodedRoomScopedControlAction::RevocationCutoff(_) => channel,
        // ADR 0055 plan slice S34c, owner decision 32: a channel's access
        // list, its grants and their revocations, lives in the channel's own
        // scope; the Space scope never names a channel.
        DecodedRoomScopedControlAction::ChannelAccessGranted(_)
        | DecodedRoomScopedControlAction::ChannelAccessRevoked(_) => channel,
        DecodedRoomScopedControlAction::TargetInviteCreated(_) => public,
        DecodedRoomScopedControlAction::TargetInviteAccepted(_)
        | DecodedRoomScopedControlAction::TargetInviteCancelled(_) => public,
        DecodedRoomScopedControlAction::SpaceCreated(_) => public,
        // The first operation of a channel scope carries no channel proof yet.
        DecodedRoomScopedControlAction::ChannelCreated(_) => {
            channel_scope && operation.authority.channel_proof.is_none()
        }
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
        // Plan milestone M07: only members may learn a route's intake secret,
        // and a route names no channel.
        DecodedRoomScopedControlAction::SpaceMailboxRoute(_) => public,
        // ADR 0055 plan slice S35: Space-wide governance, like the join
        // policy it sits beside.
        DecodedRoomScopedControlAction::SpaceHistoryPolicySet(_)
        | DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(_) => public,
        DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(_) => channel,
        // ADR 0055 plan slice S41a: a channel's name, topic, deletion and
        // pins reach only its readers, and the Space scope never names a
        // channel; the Space's own name and deletion are Space-wide
        // governance.
        DecodedRoomScopedControlAction::ChannelUpdated(_)
        | DecodedRoomScopedControlAction::ChannelArchived(_)
        | DecodedRoomScopedControlAction::MessagePinned(_)
        | DecodedRoomScopedControlAction::MessageUnpinned(_) => channel,
        DecodedRoomScopedControlAction::SpaceUpdated(_)
        | DecodedRoomScopedControlAction::SpaceArchived(_) => public,
        // ADR 0055 plan slice S37g, owner decision 88: a device loss states
        // the revoked device's Space-scope chain only; its channels' records
        // carry the rest, as a denial's do.
        DecodedRoomScopedControlAction::DeviceRevoked(_) => public,
        // ADR 0055 plan slice S38: ownership is Space-wide, like the Admin
        // class only the owner appoints.
        DecodedRoomScopedControlAction::OwnershipTransferred(_) => public,
        // Test round 1, T34: every member enforces the word filter, so it is
        // Space-wide governance; an approval names a message of one channel
        // and reaches only its readers, as a pin does.
        DecodedRoomScopedControlAction::WordFilterSet(_)
        | DecodedRoomScopedControlAction::WordFilterEntriesSet(_) => public,
        DecodedRoomScopedControlAction::MessageApproved(_) => channel,
        // P-MODERATION-SCALE: a purge names an account, never a channel, and
        // the new-member wait is Space-wide; a prune and slow mode reach only
        // the channel's readers, as its name does.
        DecodedRoomScopedControlAction::MemberPurged(_)
        | DecodedRoomScopedControlAction::NewMemberWaitSet(_) => public,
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

/// Shape/time checks only. Caller must verify signature, issuer permission,
/// request target, consumption and denial evidence before admitting membership.
/// Replay passes the signed acceptance time, never the receiver's current clock.
pub fn validate_target_invite_acceptance_time(
    invitation: &SignedRoomScopedOperation,
    accepted_at_ms: u64,
) -> Result<(), RoomTargetInviteTimeError> {
    let DecodedRoomScopedControlAction::TargetInviteCreated(invite) =
        decode_room_scoped_control_action(invitation)?
    else {
        return Err(RoomTargetInviteTimeError::NotTargetInvite);
    };
    if accepted_at_ms < invitation.unsigned.id_body.created_at_ms {
        return Err(RoomTargetInviteTimeError::BeforeIssue);
    }
    if accepted_at_ms >= invite.expires_at_ms {
        return Err(RoomTargetInviteTimeError::Expired);
    }
    Ok(())
}

/// Cross-carrier shape, selector and signed acceptance-time consistency only.
/// The acceptance's inline request removes the need for a side-channel
/// request; intake skew is checked separately on arrival, not against
/// acceptance time. Does not verify any signature, authority closure,
/// cancellation or consumption.
pub fn validate_target_invite_acceptance_context(
    invitation: &SignedRoomScopedOperation,
    acceptance: &SignedRoomScopedOperation,
) -> Result<(), RoomTargetInviteContextError> {
    let DecodedRoomScopedControlAction::TargetInviteCreated(invite) =
        decode_room_scoped_control_action(invitation)?
    else {
        return Err(RoomTargetInviteContextError::WrongAction);
    };
    let DecodedRoomScopedControlAction::TargetInviteAccepted(accepted) =
        decode_room_scoped_control_action(acceptance)?
    else {
        return Err(RoomTargetInviteContextError::WrongAction);
    };
    let request = &accepted.request.unsigned;
    if invitation.unsigned.id_body.scope.room_id != request.room_id
        || acceptance.unsigned.id_body.scope.room_id != request.room_id
        || invitation.unsigned.operation_id != request.invite_operation_id
        || accepted.invite_operation_id != invitation.unsigned.operation_id
        || accepted.target_account_id != invite.target_account_id
        || accepted.target_account_id != request.requester_account_id
    {
        return Err(RoomTargetInviteContextError::BindingMismatch);
    }
    let accepted_at_ms = acceptance.unsigned.id_body.created_at_ms;
    validate_target_invite_acceptance_time(invitation, accepted_at_ms)?;
    Ok(())
}

/// Binding only; does not authorize cancellation or establish that the invite
/// is still unconsumed. Those checks require complete authority/causal replay.
pub fn validate_target_invite_cancellation_context(
    invitation: &SignedRoomScopedOperation,
    cancellation: &SignedRoomScopedOperation,
) -> Result<(), RoomTargetInviteContextError> {
    if !matches!(
        decode_room_scoped_control_action(invitation)?,
        DecodedRoomScopedControlAction::TargetInviteCreated(_)
    ) {
        return Err(RoomTargetInviteContextError::WrongAction);
    }
    let DecodedRoomScopedControlAction::TargetInviteCancelled(cancelled) =
        decode_room_scoped_control_action(cancellation)?
    else {
        return Err(RoomTargetInviteContextError::WrongAction);
    };
    if invitation.unsigned.id_body.scope.room_id != cancellation.unsigned.id_body.scope.room_id
        || invitation.unsigned.operation_id != cancelled.invite_operation_id
    {
        return Err(RoomTargetInviteContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only; does not verify the device signature, issuer permission or
/// that this genesis is the Space's still-current authority.
pub fn validate_space_created_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomSpaceCreatedContextError> {
    let DecodedRoomScopedControlAction::SpaceCreated(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomSpaceCreatedContextError::WrongAction);
    };
    let body = &operation.unsigned.id_body;
    let expected_room_id = derive_room_scoped_room_id(&action.genesis)?;
    if let Some(slots) = action.genesis.group_channels {
        let channel = |nonce| {
            derive_room_channel_id(&RoomChannelIdBody {
                version: action.version,
                room_id: expected_room_id,
                nonce,
            })
        };
        let text = channel(slots.text_nonce)?;
        let voice = channel(slots.voice_nonce)?;
        let key_line = derive_space_key_line_id(expected_room_id);
        if text == voice || text == key_line || voice == key_line {
            return Err(RoomSpaceCreatedContextError::BindingMismatch);
        }
    }
    if body.author_seq != 1
        || body.previous_operation_id.is_some()
        || !body.causal_parents.is_empty()
        || body.authority.authorizing_grant.kind != RoomScopedGrantKind::PUBLIC_GENESIS
        || body.author_account_id != action.genesis.creator_account_id
        || body.author_device_id != action.genesis.creator_device_id
        || body.author_device_generation != action.genesis.creator_device_generation
        || body.scope.room_id != expected_room_id
    {
        return Err(RoomSpaceCreatedContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only; does not verify the device signature, issuer permission or
/// that this is the channel's still-current founding operation.
pub fn validate_channel_created_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomChannelCreatedContextError> {
    let DecodedRoomScopedControlAction::ChannelCreated(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomChannelCreatedContextError::WrongAction);
    };
    let body = &operation.unsigned.id_body;
    let expected_channel_id = derive_room_channel_id(&action.channel)?;
    if body.scope.channel_id != Some(expected_channel_id)
        || action.channel.room_id != body.scope.room_id
        || body.authority.channel_proof.is_some()
    {
        return Err(RoomChannelCreatedContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only; does not verify the device signature, issuer permission or
/// that this is the category's only admitted creation (the reducer checks
/// that; see `ScopedRejectReason::CategoryAlreadyExists`). Unlike
/// `validate_channel_created_context`, there is no per-category authority
/// scope to bind a derived id against -- `CATEGORY_CREATED` lives in the
/// one shared `SPACE_GOVERNANCE` scope -- so the only structural fact this
/// checks is that the carried id body actually names the room this
/// operation is scoped to, exactly as `validate_channel_created_context`
/// rejects a channel body naming a foreign room.
pub fn validate_category_created_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomCategoryCreatedContextError> {
    let DecodedRoomScopedControlAction::CategoryCreated(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomCategoryCreatedContextError::WrongAction);
    };
    let body = &operation.unsigned.id_body;
    if action.category.room_id != body.scope.room_id {
        return Err(RoomCategoryCreatedContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only; does not verify the device signature, issuer permission or
/// that this announcement is the channel's still-current epoch. `previous`
/// must be supplied whenever the announcement itself names a previous epoch
/// (`MEMBERSHIP_CHANGED`/`ROTATED`); its identity must then equal the named
/// `previous_epoch_id` and its epoch number must be strictly smaller than
/// the announcement's own. Full authority/causal replay of both the
/// announcement and its named predecessor remain required separately.
pub fn validate_channel_key_epoch_context(
    operation: &SignedRoomScopedOperation,
    previous: Option<&ChannelKeyEpochIdBody>,
) -> Result<(), ChannelKeyEpochContextError> {
    let DecodedRoomScopedControlAction::ChannelKeyEpoch(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(ChannelKeyEpochContextError::WrongAction);
    };
    let body = &operation.unsigned.id_body;
    // P-KEY-BUNDLE section 1: a channel's line in its own scope, the Space's
    // line in the Space scope.
    let in_line_scope = match body.scope.kind {
        RoomScopeKind::CHANNEL_AUTHORITY => body.scope.channel_id == Some(action.epoch.channel_id),
        RoomScopeKind::SPACE_GOVERNANCE => {
            action.epoch.channel_id == derive_space_key_line_id(body.scope.room_id)
        }
        _ => false,
    };
    if !in_line_scope
        || body.scope.room_id != action.epoch.room_id
        || body.author_account_id != action.epoch.issuer_account_id
        || body.author_device_id != action.epoch.issuer_device_id
        || body.author_device_generation != action.epoch.issuer_device_generation
    {
        return Err(ChannelKeyEpochContextError::BindingMismatch);
    }
    match (action.previous_epoch_id, previous) {
        (None, _) => Ok(()),
        (Some(_), None) => Err(ChannelKeyEpochContextError::MissingPreviousEpoch),
        (Some(id), Some(previous)) => {
            if id != derive_channel_key_epoch_id(previous)? {
                return Err(ChannelKeyEpochContextError::BindingMismatch);
            }
            if action.epoch.epoch <= previous.epoch {
                return Err(ChannelKeyEpochContextError::NonIncreasingEpoch);
            }
            Ok(())
        }
    }
}

/// Binding only (ADR 0055 owner decision 28): a leave (`MEMBER_LEFT`) is
/// authored by its own subject, and a kick or a ban never is -- leaving is
/// the self-service form of ending one's own membership. Does not verify the
/// device signature, the author's permission, the named membership
/// incarnation or the cutoffs against any history.
pub fn validate_scoped_denial_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedDenialContextError> {
    let DecodedRoomScopedControlAction::Denial(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomScopedDenialContextError::WrongAction);
    };
    let self_authored = operation.unsigned.id_body.author_account_id == action.subject_account_id;
    if self_authored != (action.kind == RoomScopedDenialKind::MEMBER_LEFT) {
        return Err(RoomScopedDenialContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S37g, owner decision 88): a device loss
/// is authored by another device of the account it names -- never by the
/// revoked device, which could otherwise state its own cutoff. Does not verify
/// the device signature, that the author is active in the revoking manifest or
/// a later one, that the revoked device is not, or the cutoffs against any
/// history.
pub fn validate_device_revoked_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedDenialContextError> {
    let DecodedRoomScopedControlAction::DeviceRevoked(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomScopedDenialContextError::WrongAction);
    };
    let body = &operation.unsigned.id_body;
    let by_revoked_device = body.author_device_id == action.device_id
        && body.author_device_generation == action.device_generation;
    if body.author_account_id != action.subject_account_id || by_revoked_device {
        return Err(RoomScopedDenialContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S38): an ownership transfer never names
/// its own author as the new owner. Does not verify the device signature,
/// that the author owns the Space at the transfer, or that the named
/// incarnation is the new owner's current membership.
pub fn validate_ownership_transfer_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomOwnershipTransferContextError> {
    let DecodedRoomScopedControlAction::OwnershipTransferred(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomOwnershipTransferContextError::WrongAction);
    };
    if operation.unsigned.id_body.author_account_id == action.new_owner_account_id {
        return Err(RoomOwnershipTransferContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 owner decisions 28, 32 and 33): `record` is a
/// channel's cutoff record of exactly `revocation`, in the same room -- a
/// Space-scope denial, whose own subject the record must name; a Space-scope
/// role unassignment, role update, role deletion or Admin removal; since plan
/// slice S37g a Space-scope device loss (owner decision 88), whose account the
/// record must name, whose revoked device alone its cutoffs may list, and
/// which that device may not record itself; since plan slice S38 a
/// Space-scope ownership transfer, whose author -- the old owner -- the record
/// must name; or, in the record's own channel scope, a channel access
/// revocation (plan slice S34c) -- whose subjects (the grant's subject, the
/// role's holders, every member) only a reducer knows. Does not verify either
/// signature, the record author's permission, that an update reduces its
/// role's mask, that the subject lost anything, or the cutoffs against any
/// history.
pub fn validate_revocation_cutoff_context(
    revocation: &SignedRoomScopedOperation,
    record: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedDenialContextError> {
    let DecodedRoomScopedControlAction::RevocationCutoff(cutoff) =
        decode_room_scoped_control_action(record)?
    else {
        return Err(RoomScopedDenialContextError::WrongAction);
    };
    let revocation_body = &revocation.unsigned.id_body;
    let record_body = &record.unsigned.id_body;
    let in_space = revocation_body.scope.kind == RoomScopeKind::SPACE_GOVERNANCE;
    // A channel's own access revocation is recorded in that channel only.
    let in_record_channel = revocation_body.scope == record_body.scope;
    let (subject_bound, scope_bound) = match decode_room_scoped_control_action(revocation)? {
        DecodedRoomScopedControlAction::Denial(denied) => (
            denied.subject_account_id == cutoff.subject_account_id,
            in_space,
        ),
        DecodedRoomScopedControlAction::RoleUnassigned(_)
        | DecodedRoomScopedControlAction::RoleUpdated(_)
        | DecodedRoomScopedControlAction::RoleDeleted(_)
        | DecodedRoomScopedControlAction::AdminRemoved(_)
        | DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(_) => (true, in_space),
        DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(_) => {
            (true, in_record_channel)
        }
        DecodedRoomScopedControlAction::OwnershipTransferred(_) => (
            revocation_body.author_account_id == cutoff.subject_account_id,
            in_space,
        ),
        DecodedRoomScopedControlAction::ChannelAccessRevoked(_) => (true, in_record_channel),
        DecodedRoomScopedControlAction::DeviceRevoked(loss) => {
            let device_chains_only = cutoff.cutoffs.as_slice().iter().all(|chain| {
                chain.device_id == loss.device_id
                    && chain.device_generation == loss.device_generation
            });
            let by_revoked_device = record_body.author_account_id == loss.subject_account_id
                && record_body.author_device_id == loss.device_id
                && record_body.author_device_generation == loss.device_generation;
            (
                loss.subject_account_id == cutoff.subject_account_id
                    && device_chains_only
                    && !by_revoked_device,
                in_space,
            )
        }
        _ => return Err(RoomScopedDenialContextError::WrongAction),
    };
    if !scope_bound
        || revocation_body.scope.room_id != record_body.scope.room_id
        || cutoff.revocation_id != revocation.unsigned.operation_id
        || !subject_bound
    {
        return Err(RoomScopedDenialContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S34c, owner decision 32): `revocation`
/// names `grant`, a `CHANNEL_ACCESS_GRANTED` of its own channel -- both live
/// in that one channel's `CHANNEL_AUTHORITY` scope. Does not verify either
/// signature, the revoker's permission or access, that the revocation
/// causally follows the grant, or that the grant is still in force.
pub fn validate_channel_access_revocation_context(
    grant: &SignedRoomScopedOperation,
    revocation: &SignedRoomScopedOperation,
) -> Result<(), RoomChannelAccessContextError> {
    if !matches!(
        decode_room_scoped_control_action(grant)?,
        DecodedRoomScopedControlAction::ChannelAccessGranted(_)
    ) {
        return Err(RoomChannelAccessContextError::WrongAction);
    }
    let DecodedRoomScopedControlAction::ChannelAccessRevoked(action) =
        decode_room_scoped_control_action(revocation)?
    else {
        return Err(RoomChannelAccessContextError::WrongAction);
    };
    if grant.unsigned.id_body.scope != revocation.unsigned.id_body.scope
        || grant.unsigned.operation_id != action.grant_operation_id
    {
        return Err(RoomChannelAccessContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S33a, owner decision 30): `operation`
/// -- a `ROLE_UPDATED`, `ROLE_DELETED` or `ROLE_ASSIGNED`, or since plan slice
/// S34c a channel's `CHANNEL_ACCESS_GRANTED` to a role, or since
/// P-ROLE-PERMISSIONS-2 a channel permission override of a role -- names `definition`,
/// a `ROLE_DEFINED` of the same room, as its role. Does not verify either
/// signature, the author's permission, or that the role is still defined.
pub fn validate_role_reference_context(
    definition: &SignedRoomScopedOperation,
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedRoleContextError> {
    if !matches!(
        decode_room_scoped_control_action(definition)?,
        DecodedRoomScopedControlAction::RoleDefined(_)
    ) {
        return Err(RoomScopedRoleContextError::WrongAction);
    }
    let role_id = match decode_room_scoped_control_action(operation)? {
        DecodedRoomScopedControlAction::RoleUpdated(action) => action.role_id,
        DecodedRoomScopedControlAction::RoleDeleted(action) => action.role_id,
        DecodedRoomScopedControlAction::RoleAssigned(action) => action.role_id,
        DecodedRoomScopedControlAction::ChannelAccessGranted(RoomChannelAccessGrantedAction {
            grantee: RoomChannelAccessGrantee::Role { role_id },
            ..
        })
        | DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(
            RoomChannelPermissionOverrideSetAction {
                target: RoomPermissionOverrideTarget::Role { role_id },
                ..
            },
        ) => role_id,
        _ => return Err(RoomScopedRoleContextError::WrongAction),
    };
    if definition.unsigned.id_body.scope.room_id != operation.unsigned.id_body.scope.room_id
        || definition.unsigned.operation_id != role_id
    {
        return Err(RoomScopedRoleContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S33a, owner decision 30):
/// `unassignment` names `assignment`, a `ROLE_ASSIGNED` of the same room.
/// Does not verify either signature, the author's permission, or that the
/// assignment is still in force.
pub fn validate_role_unassignment_context(
    assignment: &SignedRoomScopedOperation,
    unassignment: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedRoleContextError> {
    if !matches!(
        decode_room_scoped_control_action(assignment)?,
        DecodedRoomScopedControlAction::RoleAssigned(_)
    ) {
        return Err(RoomScopedRoleContextError::WrongAction);
    }
    let DecodedRoomScopedControlAction::RoleUnassigned(action) =
        decode_room_scoped_control_action(unassignment)?
    else {
        return Err(RoomScopedRoleContextError::WrongAction);
    };
    if assignment.unsigned.id_body.scope.room_id != unassignment.unsigned.id_body.scope.room_id
        || assignment.unsigned.operation_id != action.assignment_operation_id
    {
        return Err(RoomScopedRoleContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S33a, owner decision 30): `removal`
/// names `appointment`, an `ADMIN_APPOINTED` of the same room. Does not
/// verify either signature, that the owner authored either, or that the
/// appointment is still in force.
pub fn validate_admin_removal_context(
    appointment: &SignedRoomScopedOperation,
    removal: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedRoleContextError> {
    if !matches!(
        decode_room_scoped_control_action(appointment)?,
        DecodedRoomScopedControlAction::AdminAppointed(_)
    ) {
        return Err(RoomScopedRoleContextError::WrongAction);
    }
    let DecodedRoomScopedControlAction::AdminRemoved(action) =
        decode_room_scoped_control_action(removal)?
    else {
        return Err(RoomScopedRoleContextError::WrongAction);
    };
    if appointment.unsigned.id_body.scope.room_id != removal.unsigned.id_body.scope.room_id
        || appointment.unsigned.operation_id != action.appointment_operation_id
    {
        return Err(RoomScopedRoleContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S41a): `unpin` names `pin`, a
/// `MESSAGE_PINNED` of its own channel -- both live in that one channel's
/// `CHANNEL_AUTHORITY` scope. Does not verify either signature, the author's
/// permission or access, that the unpin causally follows the pin, or that
/// the pin is still live.
pub fn validate_message_unpin_context(
    pin: &SignedRoomScopedOperation,
    unpin: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedPinContextError> {
    if !matches!(
        decode_room_scoped_control_action(pin)?,
        DecodedRoomScopedControlAction::MessagePinned(_)
    ) {
        return Err(RoomScopedPinContextError::WrongAction);
    }
    let DecodedRoomScopedControlAction::MessageUnpinned(action) =
        decode_room_scoped_control_action(unpin)?
    else {
        return Err(RoomScopedPinContextError::WrongAction);
    };
    if pin.unsigned.id_body.scope != unpin.unsigned.id_body.scope
        || pin.unsigned.operation_id != action.pin_operation_id
    {
        return Err(RoomScopedPinContextError::BindingMismatch);
    }
    Ok(())
}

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
    RoomRevocationCutoffAction,
    "room-revocation-cutoff-action-v1",
    ROOM_REVOCATION_CUTOFF_ACTION_BYTES
);
canonical!(
    RoomDeviceRevokedAction,
    "room-device-revoked-action-v1",
    ROOM_DEVICE_REVOKED_ACTION_BYTES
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
canonical!(
    ChannelKeyEpochAnnouncementAction,
    "channel-key-epoch-announcement-action-v1",
    CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES,
    "invalid channel key epoch announcement"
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
    RoomOwnershipTransferredAction,
    "room-ownership-transferred-action-v1",
    ROOM_OWNERSHIP_TRANSFERRED_ACTION_BYTES
);
canonical!(
    SpaceMailboxRouteAction,
    "space-mailbox-route-action-v1",
    ROOM_SPACE_MAILBOX_ROUTE_ACTION_BYTES
);
impl private::Sealed for RoomScopedGenesisIdBody {}
impl CanonicalBody for RoomScopedGenesisIdBody {
    const BODY_NAME: &'static str = "room-scoped-genesis-id-body-v1";
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_GENESIS_ID_BODY_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid space genesis id body"))
    }
}
/// Whether `action` may be a statement-free loss (P-SPACE-AUTHZ section 6):
/// a role update, deletion or unassignment, an Admin removal, a channel
/// access revocation, an ownership transfer, or a leave.
fn takes_statement_free(action: &DecodedRoomScopedControlAction) -> bool {
    match action {
        DecodedRoomScopedControlAction::RoleUpdated(_)
        | DecodedRoomScopedControlAction::RoleDeleted(_)
        | DecodedRoomScopedControlAction::RoleUnassigned(_)
        | DecodedRoomScopedControlAction::AdminRemoved(_)
        | DecodedRoomScopedControlAction::ChannelAccessRevoked(_)
        | DecodedRoomScopedControlAction::OwnershipTransferred(_)
        | DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(_)
        | DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(_) => true,
        DecodedRoomScopedControlAction::Denial(denial) => {
            denial.kind == RoomScopedDenialKind::MEMBER_LEFT
        }
        _ => false,
    }
}

impl private::Sealed for RoomScopedControlAction {}
impl CanonicalBody for RoomScopedControlAction {
    const BODY_NAME: &'static str = "room-scoped-control-action-v1";
    const MAX_BODY_BYTES: usize =
        ROOM_SCOPED_CONTROL_BODY_BYTES + 8 + ROOM_SCOPED_CONTROL_EXTENSION_BYTES;
    const MAX_EXTENSION_BYTES: usize = ROOM_SCOPED_CONTROL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    /// An action this build does not know leaves the wrapper well formed:
    /// [`RoomScopedControlAction::decode`] reports it. A known one carries
    /// the statement-free flag only as a loss that may.
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let decoded = match self.decode() {
            Ok(decoded) => Some(decoded),
            Err(CanonicalWireError::Unknown(_)) => None,
            Err(_) => return Err(CanonicalShapeError::new("invalid scoped control wrapper")),
        };
        if self
            .ext
            .anchor
            .as_ref()
            .is_some_and(|anchor| anchor.validate_shape().is_err())
        {
            return Err(CanonicalShapeError::new("invalid scoped control anchor"));
        }
        if self.is_statement_free()
            && decoded
                .as_ref()
                .is_some_and(|action| !takes_statement_free(action))
        {
            return Err(CanonicalShapeError::new(
                "only a loss without channel records is statement-free",
            ));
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
    #[error("space avatar ciphertext size is inconsistent with its image reference")]
    InvalidCiphertextSize,
    #[error("channel update names no new name, topic or icon")]
    EmptyChannelUpdate,
    #[error("governance checkpoint covers no chain or holds no state row")]
    EmptyCheckpoint,
    #[error("channel topic is padded or holds a control character other than a line feed")]
    InvalidChannelTopic,
    #[error("role colour is past 0xFFFFFF")]
    InvalidRoleColor,
    #[error("icon id is not kebab-case ASCII within its bound")]
    InvalidIconId,
    #[error("word filter entry is padded, holds a control character or `*`, or no letter")]
    InvalidWordFilterEntry,
    #[error("word filter presets are not strictly ascending by list")]
    InvalidWordFilterPresets,
    #[error("word filter hold retention is outside 1 to 90 days")]
    InvalidWordFilterHoldDays,
    #[error("word filter page is past the last page")]
    InvalidWordFilterPage,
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
    #[error("channel key epoch is not strictly greater than its named previous epoch")]
    NonIncreasingEpoch,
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
pub enum RoomOwnershipTransferContextError {
    #[error("ownership transfer context has the wrong control action")]
    WrongAction,
    #[error("ownership transfer names its own author as the new owner")]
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
