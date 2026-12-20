//! The room-scoped governance record header (ADR 0055 plan slices S46j and
//! S46m).
//!
//! Wire types only. Every GOVERNANCE operation's body is a
//! [`GovernanceRecord`]: its header, required since plan slice S46m, then
//! today's action unchanged. The evaluator that judges a record's named
//! subjects and authority (plan slice S46k, `hub_room`) does not live here:
//! since design note 25 W2 a header names only the heads of each subject, and
//! every device derives the subject clock from them. This module only
//! encodes, decodes and shape-checks the header's own fields.
//!
//! **What a record cannot state.** A record's id is derived from its body,
//! header included, so a header can never name its own record.
//! `TARGET_INVITE_CREATED` founds `INVITE(its own id)` and `ROLE_DEFINED`
//! founds `ROLE(its own id)`: such a record leaves that write out of its
//! header, since it supersedes nothing and its clock is the record's own dot.
//! `SPACE_CREATED` is its own authority, the root of every other: its header
//! names no authority at all. A receiver restores both from the record
//! alone. A header may therefore write no subject and name no authority;
//! whether its writes are the ones its action implies, and its authority
//! the one its kind needs, is the evaluator's check, not a shape one.
//!
//! **Open subjects (P-FORWARD-COMPAT slice 4).** A subject tag, or a Space or
//! channel field, this build does not know still decodes: an unknown field is
//! a bare code, and an unknown subject tag is followed by its body as one
//! length-prefixed byte string, the rule every subject added after the
//! twenty below follows, so a reader skips it without knowing its layout. A
//! record naming one is opaque to this build
//! ([`GovernanceRecord::decode_action`]).

use crate::codec::canonical_body;
use std::fmt;

use crate::room_permission_controls::RoomPermissionOverrideTarget;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        UnknownPart, decode_canonical_body, encode_canonical_body, private, validate_nested_body,
    },
    domains::IdentifierDomain,
    ids::{
        AccountId, ChainRef, ChannelKeyEpochId, DeviceId, RoomCategoryId, RoomChannelId,
        RoomOperationId,
    },
    limits::{
        GOVERNANCE_HEADER_BODY_BYTES, GOVERNANCE_HEADER_READS, GOVERNANCE_HEADER_WRITES,
        GOVERNANCE_NAMED_IDS, ROOM_AUTOMOD_DOMAIN_PAGES, ROOM_OPERATION_BODY_BYTES,
        ROOM_SCOPED_CHAIN_REF_ID_BODY_BYTES, ROOM_SCOPED_CONTROL_EXTENSION_BYTES,
        ROOM_WORD_FILTER_PAGES, SMALL_EXTENSION_BYTES, SUBJECT_KEY_BYTES, SUBJECT_READ_BYTES,
        SUBJECT_WRITE_BYTES, UNKNOWN_SUBJECT_BODY_BYTES,
    },
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomChannelAccessGrantee, RoomScopedControlAction,
        RoomScopedControlDecodeError, RoomScopedControlKind, RoomScopedUnknownAction,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};

/// A field enum's wire code: its declaration index, a Postcard varint as a
/// unit enum variant's always was. A code this build does not know is
/// `Unknown` (P-FORWARD-COMPAT slice 4); a field carries no body, so nothing
/// follows it.
macro_rules! open_field {
    ($name:ident, $($variant:ident = $code:literal),+ $(,)?) => {
        impl $name {
            /// The field's wire code.
            #[must_use]
            pub const fn code(self) -> u16 {
                match self {
                    $(Self::$variant => $code,)+
                    Self::Unknown(code) => code,
                }
            }

            const fn from_code(code: u16) -> Self {
                match code {
                    $($code => Self::$variant,)+
                    code => Self::Unknown(code),
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_u16(self.code())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                u16::deserialize(deserializer).map(Self::from_code)
            }
        }
    };
}

/// The Space setting a [`SubjectKey::SpaceField`] subject names (ADR 0055
/// plan slice S46j): `SPACE_UPDATED` writes `Name`, `SPACE_AVATAR_SET`
/// writes `Avatar`, `SPACE_JOIN_POLICY_SET` writes `JoinPolicy`, and
/// `SPACE_HISTORY_POLICY_SET` writes `HistoryPolicy`. Since plan slice S38
/// `OWNERSHIP_OFFERED` writes `Owner`, the Space's owner after its
/// genesis, which a role assignment may read. Since test round 1, T34
/// `WORD_FILTER_SET` writes `WordFilter`, the word filter's settings, and
/// since P-SPACE-CHECKPOINTS a Space-scope `GOVERNANCE_CHECKPOINT` writes
/// `Checkpoint`, an even code an older build ignores. Since
/// P-MODERATION-SCALE `NEW_MEMBER_WAIT_SET` writes `NewMemberWait`, an odd
/// code: a build that does not know it stops managing the Space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpaceField {
    Name,
    Avatar,
    JoinPolicy,
    HistoryPolicy,
    Owner,
    WordFilter,
    Checkpoint,
    NewMemberWait,
    Description,
    Infrastructure,
    /// The Space-wide GIPHY content rating (test round 1, GIFs, D2).
    GiphyRating,
    /// AutoMod's link, mention and spam settings (2026-11-27).
    AutoMod,
    /// The join guard, lockdown and join rate (moderation pack,
    /// 2026-11-27): an odd code, as it changes who joins.
    JoinGuard,
    /// Space onboarding's welcome, rules and questions
    /// (`ONBOARDING_SET`): an odd code, as it changes what content counts.
    Onboarding,
    /// 2026-11-29 covers: the Space's banner, written by `SPACE_UPDATED`'s
    /// `ext.banner`; an odd code, as a governance checkpoint commits it.
    Banner,
    /// "My sounds": whether members may play their own sounds
    /// (`SPACE_PERSONAL_SOUNDS_SET`). An even code: an older build ignores
    /// it, and a Space without it allows them.
    PersonalSounds,
    /// A field this build does not know, by its code.
    Unknown(u16),
}

open_field!(
    SpaceField,
    Name = 0,
    Avatar = 1,
    JoinPolicy = 2,
    HistoryPolicy = 3,
    Owner = 4,
    WordFilter = 5,
    Checkpoint = 6,
    NewMemberWait = 7,
    Description = 8,
    Infrastructure = 10,
    GiphyRating = 11,
    AutoMod = 12,
    JoinGuard = 13,
    PersonalSounds = 14,
    Onboarding = 15,
    Banner = 17,
);

/// The channel setting a [`SubjectKey::ChannelField`] subject names (ADR
/// 0055 plan slice S46j): `CHANNEL_UPDATED` writes `Name`, `Topic` and/or
/// `Icon` (test round 1, T10), and `CHANNEL_PLACEMENT_SET` writes
/// `Placement`. A channel-scope `GOVERNANCE_CHECKPOINT` writes `Checkpoint`
/// (P-SPACE-CHECKPOINTS slice SC5), and `CHANNEL_SLOW_MODE_SET` writes
/// `SlowMode`, an odd code (P-MODERATION-SCALE). `CHANNEL_APP_SET` writes
/// `App`, an odd code (plan slice S1): it changes which app and which state
/// epoch the channel's readers run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelField {
    Name,
    Topic,
    Placement,
    Icon,
    Checkpoint,
    SlowMode,
    /// #214: a voice channel's own text chat, written by `CHANNEL_UPDATED`.
    Chat,
    /// ADR 0061: `CHANNEL_PERMISSION_SYNC_SET`, an odd code.
    PermissionSync,
    /// Plan slice S1: `CHANNEL_APP_SET`, an odd code.
    App,
    /// Threads: `FORUM_TAGS_SET`, a forum channel's tag list.
    ForumTags,
    /// 2026-11-29 covers: the channel's cover, written by
    /// `CHANNEL_UPDATED`'s `ext.cover`; an odd code, as a governance
    /// checkpoint commits it.
    Cover,
    /// A field this build does not know, by its code.
    Unknown(u16),
}

open_field!(
    ChannelField,
    Name = 0,
    Topic = 1,
    Placement = 2,
    Icon = 3,
    Checkpoint = 4,
    SlowMode = 5,
    PermissionSync = 7,
    Chat = 9,
    App = 11,
    ForumTags = 12,
    Cover = 13,
);

/// The body of a subject this build does not know, kept byte for byte so a
/// record naming it re-encodes as signed: at most
/// [`UNKNOWN_SUBJECT_BODY_BYTES`], held inline so a [`SubjectKey`] stays
/// `Copy`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnknownSubjectBody {
    len: u8,
    bytes: [u8; UNKNOWN_SUBJECT_BODY_BYTES],
}

impl UnknownSubjectBody {
    /// `None` past [`UNKNOWN_SUBJECT_BODY_BYTES`].
    #[must_use]
    pub fn new(body: &[u8]) -> Option<Self> {
        let len = u8::try_from(body.len()).ok()?;
        let mut bytes = [0; UNKNOWN_SUBJECT_BODY_BYTES];
        bytes.get_mut(..body.len())?.copy_from_slice(body);
        Some(Self { len, bytes })
    }

    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

impl fmt::Debug for UnknownSubjectBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("UnknownSubjectBody")
            .field(&self.as_slice())
            .finish()
    }
}

/// Every subject kind a room-scoped governance record can name (ADR 0055
/// plan slice S46j). Declaration order here is the wire tag order only; it
/// carries no meaning, and `SubjectKey` derives no `Ord`. A tag past the
/// known ones decodes as [`SubjectKey::Unknown`] (see the module
/// documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubjectKey {
    /// `SPACE`: the Space genesis record. Written once, by `SPACE_CREATED`.
    Space,
    /// `SPACE_FIELD(f)`: one Space setting.
    SpaceField(SpaceField),
    /// `SPACE_ARCHIVED`: the Space's deletion record, terminal.
    SpaceArchived,
    /// `MEMBER(account)`: an account's membership in the Space.
    Member(AccountId),
    /// `INVITE(invite id)`: a target invite, keyed by its
    /// `TARGET_INVITE_CREATED` operation id.
    Invite(RoomOperationId),
    /// `ROLE(role id)`: a role, keyed by its `ROLE_DEFINED` operation id.
    Role(RoomOperationId),
    /// `ASSIGN(incarnation, role id)`: one membership incarnation's
    /// assignment to one role.
    Assign {
        membership_operation_id: RoomOperationId,
        role_id: RoomOperationId,
    },
    /// `ADMIN(incarnation)`: one membership incarnation's Admin class.
    Admin(RoomOperationId),
    /// `CATEGORY(id)`: a channel category.
    Category(RoomCategoryId),
    /// `CHANNEL(id)`: a channel genesis record. Written once, by
    /// `CHANNEL_CREATED`.
    Channel(RoomChannelId),
    /// `CHANNEL_FIELD(id, f)`: one channel setting.
    ChannelField {
        channel_id: RoomChannelId,
        field: ChannelField,
    },
    /// `CHANNEL_ARCHIVED(id)`: a channel's deletion record, terminal.
    ChannelArchived(RoomChannelId),
    /// `ACCESS(channel, grantee)`: one channel access grant.
    Access {
        channel_id: RoomChannelId,
        grantee: RoomChannelAccessGrantee,
    },
    /// `EPOCH(channel, epoch id)`: one channel key epoch announcement.
    Epoch {
        channel_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    },
    /// `PIN(channel, message)`: one pinned message, keyed by the pinned
    /// message's create operation id.
    Pin {
        channel_id: RoomChannelId,
        message_create_operation_id: RoomOperationId,
    },
    /// `WORD_FILTER_PAGE(page)`: one page of the Space's word-filter entries
    /// (test round 1, T34), below `ROOM_WORD_FILTER_PAGES`.
    WordFilterPage(u8),
    /// `AUTOMOD_DOMAIN_PAGE(page)`: one page of the Space's AutoMod
    /// link-filter domains (2026-11-27), below `ROOM_AUTOMOD_DOMAIN_PAGES`.
    /// Tag 30, even: a build that does not know it ignores the record.
    AutoModDomainPage(u8),
    /// `APPROVAL(channel, revision)`: a moderator's approval of one message
    /// revision the word filter holds (test round 1, T34), keyed by the
    /// revision's operation id.
    Approval {
        channel_id: RoomChannelId,
        revision_operation_id: RoomOperationId,
    },
    Everyone,
    PermissionOverride {
        channel_id: RoomChannelId,
        target: RoomPermissionOverrideTarget,
    },
    /// `JOIN_LINK(link id)` (6e E1): a join link, keyed by its
    /// `JOIN_LINK_CREATED` operation id, which founds it under that id.
    /// Its revocations write it, and so does each invite minted through a
    /// link with a use limit, so a later invite's clock shows every use and
    /// revocation it had seen; an invite through an unlimited link only reads
    /// it. Tag 24, even: a build that does not know it ignores the record.
    JoinLink(RoomOperationId),
    /// `CATEGORY_OVERRIDE(category, target)` (ADR 0061): one target's
    /// override of a category. Tag 25, odd: it changes authority.
    CategoryPermissionOverride {
        category_id: RoomCategoryId,
        target: RoomPermissionOverrideTarget,
    },
    /// `DEVICE_PAST(account, device, generation)` (ADR 0062 R3): the fixes
    /// of one removed device's past. Tag 27, odd: it changes what counts.
    DevicePast {
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    },
    /// `SOUND(sound id)` (soundboard, 2026-11-18 design 2.3): one sound of
    /// the Space's pack, keyed by its `SPACE_SOUND_ADDED` operation id, which
    /// founds it under that id. Its updates and removal write it. Tag 28,
    /// even: a build that does not know it ignores the record.
    Sound(RoomOperationId),
    /// `THREAD(thread)` (docs/design/threads.md): one thread's settings,
    /// keyed by its `THREAD_CREATED` operation id, which founds it under that
    /// id. Its updates write it. Tag 29: a build that does not know it
    /// ignores the record.
    Thread(RoomOperationId),
    /// `ONBOARDED(incarnation)` (Space onboarding): one membership
    /// incarnation's acceptance of the Space's onboarding, keyed by its
    /// membership operation id. Tag 31, odd: it changes what content counts.
    Onboarded(RoomOperationId),
    /// A subject this build does not know, including unallocated20/22.
    Unknown {
        tag: u16,
        body: UnknownSubjectBody,
    },
}

impl SubjectKey {
    /// The code of the part of this subject this build does not know -- its
    /// tag, or its Space or channel field -- if any. An odd code is critical,
    /// as a kind code is (P-FORWARD-COMPAT D2).
    #[must_use]
    pub const fn unknown_code(&self) -> Option<u16> {
        match self {
            Self::Unknown { tag, .. } => Some(*tag),
            Self::PermissionOverride {
                target: RoomPermissionOverrideTarget::Unknown { .. },
                ..
            } => Some(23),
            Self::CategoryPermissionOverride {
                target: RoomPermissionOverrideTarget::Unknown { .. },
                ..
            } => Some(25),
            Self::SpaceField(SpaceField::Unknown(code))
            | Self::ChannelField {
                field: ChannelField::Unknown(code),
                ..
            } => Some(*code),
            _ => None,
        }
    }

    /// Every named identifier is nonzero. Does not check that the subject
    /// matches the action it accompanies -- the evaluator does (plan slice
    /// S46k).
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        match self {
            Self::Space | Self::SpaceField(_) | Self::SpaceArchived | Self::Everyone => Ok(()),
            Self::PermissionOverride { channel_id, target } => {
                reject_zero_id(channel_id.as_bytes())?;
                if let RoomPermissionOverrideTarget::Role { role_id } = target {
                    reject_zero_id(role_id.as_bytes())?;
                }
                Ok(())
            }
            Self::CategoryPermissionOverride {
                category_id,
                target,
            } => {
                reject_zero_id(category_id.as_bytes())?;
                if let RoomPermissionOverrideTarget::Role { role_id } = target {
                    reject_zero_id(role_id.as_bytes())?;
                }
                Ok(())
            }
            Self::Member(account_id) => reject_zero_id(account_id.as_bytes()),
            Self::Invite(invite_operation_id)
            | Self::JoinLink(invite_operation_id)
            | Self::Sound(invite_operation_id)
            | Self::Thread(invite_operation_id)
            | Self::Onboarded(invite_operation_id) => {
                reject_zero_id(invite_operation_id.as_bytes())
            }
            Self::Role(role_id) => reject_zero_id(role_id.as_bytes()),
            Self::Assign {
                membership_operation_id,
                role_id,
            } => {
                reject_zero_id(membership_operation_id.as_bytes())?;
                reject_zero_id(role_id.as_bytes())
            }
            Self::Admin(membership_operation_id) => {
                reject_zero_id(membership_operation_id.as_bytes())
            }
            Self::Category(category_id) => reject_zero_id(category_id.as_bytes()),
            Self::Channel(channel_id) => reject_zero_id(channel_id.as_bytes()),
            Self::ChannelField {
                channel_id,
                field: _,
            } => reject_zero_id(channel_id.as_bytes()),
            Self::ChannelArchived(channel_id) => reject_zero_id(channel_id.as_bytes()),
            Self::Access {
                channel_id,
                grantee,
            } => {
                reject_zero_id(channel_id.as_bytes())?;
                grantee
                    .validate_shape()
                    .map_err(|_| RoomScopedGovernanceShapeError::ZeroIdentifier)
            }
            Self::Epoch {
                channel_id,
                epoch_id,
            } => {
                reject_zero_id(channel_id.as_bytes())?;
                reject_zero_id(epoch_id.as_bytes())
            }
            Self::Pin {
                channel_id,
                message_create_operation_id,
            } => {
                reject_zero_id(channel_id.as_bytes())?;
                reject_zero_id(message_create_operation_id.as_bytes())
            }
            Self::WordFilterPage(page) => {
                if usize::from(*page) >= ROOM_WORD_FILTER_PAGES {
                    return Err(RoomScopedGovernanceShapeError::InvalidWordFilterPage);
                }
                Ok(())
            }
            Self::AutoModDomainPage(page) => {
                if usize::from(*page) >= ROOM_AUTOMOD_DOMAIN_PAGES {
                    return Err(RoomScopedGovernanceShapeError::InvalidWordFilterPage);
                }
                Ok(())
            }
            Self::Approval {
                channel_id,
                revision_operation_id,
            } => {
                reject_zero_id(channel_id.as_bytes())?;
                reject_zero_id(revision_operation_id.as_bytes())
            }
            Self::DevicePast {
                account_id,
                device_id,
                device_generation,
            } => {
                reject_zero_id(account_id.as_bytes())?;
                reject_zero_id(device_id.as_bytes())?;
                if *device_generation == 0 {
                    return Err(RoomScopedGovernanceShapeError::ZeroIdentifier);
                }
                Ok(())
            }
            Self::Unknown { tag, .. } => {
                if *tag < KNOWN_SUBJECT_TAGS
                    || matches!(*tag, 21 | 23 | 24 | 25 | 27 | 28 | 29 | 30 | 31)
                {
                    return Err(RoomScopedGovernanceShapeError::UnknownSubjectTag);
                }
                Ok(())
            }
        }
    }
}

/// How many subject tags this build knows: `0..KNOWN_SUBJECT_TAGS`, in
/// [`SubjectKey`]'s declaration order. An unknown subject's tag is past them.
const KNOWN_SUBJECT_TAGS: u16 = 20;

/// An unknown subject's body on the wire: one length-prefixed byte string.
struct RawBody<'a>(&'a [u8]);

impl Serialize for RawBody<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(self.0)
    }
}

/// A subject as Postcard encoded the derived enum before subjects opened: a
/// varint tag, then the variant's fields in order, or nothing for a unit
/// variant. Every byte of every known subject is unchanged.
impl Serialize for SubjectKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(2)?;
        match self {
            Self::Space => {
                tuple.serialize_element(&0_u16)?;
                tuple.serialize_element(&())?;
            }
            Self::SpaceField(field) => {
                tuple.serialize_element(&1_u16)?;
                tuple.serialize_element(field)?;
            }
            Self::SpaceArchived => {
                tuple.serialize_element(&2_u16)?;
                tuple.serialize_element(&())?;
            }
            Self::Member(account_id) => {
                tuple.serialize_element(&3_u16)?;
                tuple.serialize_element(account_id)?;
            }
            Self::Invite(invite_id) => {
                tuple.serialize_element(&4_u16)?;
                tuple.serialize_element(invite_id)?;
            }
            Self::Role(role_id) => {
                tuple.serialize_element(&5_u16)?;
                tuple.serialize_element(role_id)?;
            }
            Self::Assign {
                membership_operation_id,
                role_id,
            } => {
                tuple.serialize_element(&6_u16)?;
                tuple.serialize_element(&(membership_operation_id, role_id))?;
            }
            Self::Admin(membership_operation_id) => {
                tuple.serialize_element(&7_u16)?;
                tuple.serialize_element(membership_operation_id)?;
            }
            Self::Category(category_id) => {
                tuple.serialize_element(&10_u16)?;
                tuple.serialize_element(category_id)?;
            }
            Self::Channel(channel_id) => {
                tuple.serialize_element(&11_u16)?;
                tuple.serialize_element(channel_id)?;
            }
            Self::ChannelField { channel_id, field } => {
                tuple.serialize_element(&12_u16)?;
                tuple.serialize_element(&(channel_id, field))?;
            }
            Self::ChannelArchived(channel_id) => {
                tuple.serialize_element(&13_u16)?;
                tuple.serialize_element(channel_id)?;
            }
            Self::Access {
                channel_id,
                grantee,
            } => {
                tuple.serialize_element(&14_u16)?;
                tuple.serialize_element(&(channel_id, grantee))?;
            }
            Self::Epoch {
                channel_id,
                epoch_id,
            } => {
                tuple.serialize_element(&15_u16)?;
                tuple.serialize_element(&(channel_id, epoch_id))?;
            }
            Self::Pin {
                channel_id,
                message_create_operation_id,
            } => {
                tuple.serialize_element(&17_u16)?;
                tuple.serialize_element(&(channel_id, message_create_operation_id))?;
            }
            Self::Thread(thread_id) => {
                tuple.serialize_element(&29_u16)?;
                tuple.serialize_element(&RawBody(thread_id.as_bytes()))?;
            }
            Self::Onboarded(membership) => {
                tuple.serialize_element(&31_u16)?;
                tuple.serialize_element(&RawBody(membership.as_bytes()))?;
            }
            Self::WordFilterPage(page) => {
                tuple.serialize_element(&18_u16)?;
                tuple.serialize_element(page)?;
            }
            Self::AutoModDomainPage(page) => {
                tuple.serialize_element(&30_u16)?;
                tuple.serialize_element(page)?;
            }
            Self::Approval {
                channel_id,
                revision_operation_id,
            } => {
                tuple.serialize_element(&19_u16)?;
                tuple.serialize_element(&(channel_id, revision_operation_id))?;
            }
            Self::Everyone => {
                tuple.serialize_element(&21_u16)?;
                tuple.serialize_element(&RawBody(&[]))?;
            }
            Self::PermissionOverride { channel_id, target } => {
                let bytes = postcard::to_allocvec(&(channel_id, target))
                    .map_err(serde::ser::Error::custom)?;
                if bytes.len() > UNKNOWN_SUBJECT_BODY_BYTES {
                    return Err(serde::ser::Error::custom(
                        "override subject exceeds opaque subject bound",
                    ));
                }
                tuple.serialize_element(&23_u16)?;
                tuple.serialize_element(&RawBody(&bytes))?;
            }
            Self::CategoryPermissionOverride {
                category_id,
                target,
            } => {
                let bytes = postcard::to_allocvec(&(category_id, target))
                    .map_err(serde::ser::Error::custom)?;
                if bytes.len() > UNKNOWN_SUBJECT_BODY_BYTES {
                    return Err(serde::ser::Error::custom(
                        "category override subject exceeds opaque subject bound",
                    ));
                }
                tuple.serialize_element(&25_u16)?;
                tuple.serialize_element(&RawBody(&bytes))?;
            }
            Self::JoinLink(link_operation_id) => {
                tuple.serialize_element(&24_u16)?;
                tuple.serialize_element(&RawBody(link_operation_id.as_bytes()))?;
            }
            Self::Sound(sound_id) => {
                tuple.serialize_element(&28_u16)?;
                tuple.serialize_element(&RawBody(sound_id.as_bytes()))?;
            }
            Self::DevicePast {
                account_id,
                device_id,
                device_generation,
            } => {
                let bytes = postcard::to_allocvec(&(account_id, device_id, device_generation))
                    .map_err(serde::ser::Error::custom)?;
                tuple.serialize_element(&27_u16)?;
                tuple.serialize_element(&RawBody(&bytes))?;
            }
            Self::Unknown { tag, body } => {
                tuple.serialize_element(tag)?;
                tuple.serialize_element(&RawBody(body.as_slice()))?;
            }
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for SubjectKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SubjectVisitor;
        impl<'de> Visitor<'de> for SubjectVisitor {
            type Value = SubjectKey;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged governance subject")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let tag = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                macro_rules! next {
                    ($sequence:ident, $type:ty) => {
                        $sequence
                            .next_element::<$type>()?
                            .ok_or_else(|| de::Error::invalid_length(1, &"a subject's fields"))?
                    };
                }
                let key = match tag {
                    0 => {
                        next!(sequence, ());
                        SubjectKey::Space
                    }
                    1 => SubjectKey::SpaceField(next!(sequence, SpaceField)),
                    2 => {
                        next!(sequence, ());
                        SubjectKey::SpaceArchived
                    }
                    3 => SubjectKey::Member(next!(sequence, AccountId)),
                    4 => SubjectKey::Invite(next!(sequence, RoomOperationId)),
                    5 => SubjectKey::Role(next!(sequence, RoomOperationId)),
                    6 => {
                        let (membership_operation_id, role_id) =
                            next!(sequence, (RoomOperationId, RoomOperationId));
                        SubjectKey::Assign {
                            membership_operation_id,
                            role_id,
                        }
                    }
                    7 => SubjectKey::Admin(next!(sequence, RoomOperationId)),
                    // `ROUTE(account, incarnation)`, the Space mailbox route's
                    // subject, is retired with it (ADR 0057): never reused.
                    8 => return Err(de::Error::custom("retired governance subject tag")),
                    // `DEVICE(account, device, generation)`, a room-level device loss's
                    // subject, is retired with it (ADR 0062): never reused.
                    9 => return Err(de::Error::custom("retired governance subject tag")),
                    10 => SubjectKey::Category(next!(sequence, RoomCategoryId)),
                    11 => SubjectKey::Channel(next!(sequence, RoomChannelId)),
                    12 => {
                        let (channel_id, field) = next!(sequence, (RoomChannelId, ChannelField));
                        SubjectKey::ChannelField { channel_id, field }
                    }
                    13 => SubjectKey::ChannelArchived(next!(sequence, RoomChannelId)),
                    14 => {
                        let (channel_id, grantee) =
                            next!(sequence, (RoomChannelId, RoomChannelAccessGrantee));
                        SubjectKey::Access {
                            channel_id,
                            grantee,
                        }
                    }
                    15 => {
                        let (channel_id, epoch_id) =
                            next!(sequence, (RoomChannelId, ChannelKeyEpochId));
                        SubjectKey::Epoch {
                            channel_id,
                            epoch_id,
                        }
                    }
                    17 => {
                        let (channel_id, message_create_operation_id) =
                            next!(sequence, (RoomChannelId, RoomOperationId));
                        SubjectKey::Pin {
                            channel_id,
                            message_create_operation_id,
                        }
                    }
                    18 => SubjectKey::WordFilterPage(next!(sequence, u8)),
                    30 => SubjectKey::AutoModDomainPage(next!(sequence, u8)),
                    19 => {
                        let (channel_id, revision_operation_id) =
                            next!(sequence, (RoomChannelId, RoomOperationId));
                        SubjectKey::Approval {
                            channel_id,
                            revision_operation_id,
                        }
                    }
                    21 => {
                        let body = next!(sequence, BoundedBytes<UNKNOWN_SUBJECT_BODY_BYTES>);
                        if !body.as_slice().is_empty() {
                            return Err(de::Error::custom("Everyone subject must be empty"));
                        }
                        SubjectKey::Everyone
                    }
                    23 => {
                        let body = next!(sequence, BoundedBytes<UNKNOWN_SUBJECT_BODY_BYTES>);
                        let (value, trailing): (
                            (RoomChannelId, RoomPermissionOverrideTarget),
                            &[u8],
                        ) = postcard::take_from_bytes(body.as_slice())
                            .map_err(de::Error::custom)?;
                        if !trailing.is_empty()
                            || postcard::to_allocvec(&value)
                                .map_err(de::Error::custom)?
                                .as_slice()
                                != body.as_slice()
                        {
                            return Err(de::Error::custom("override subject body is noncanonical"));
                        }
                        SubjectKey::PermissionOverride {
                            channel_id: value.0,
                            target: value.1,
                        }
                    }
                    25 => {
                        let body = next!(sequence, BoundedBytes<UNKNOWN_SUBJECT_BODY_BYTES>);
                        let (value, trailing): (
                            (RoomCategoryId, RoomPermissionOverrideTarget),
                            &[u8],
                        ) = postcard::take_from_bytes(body.as_slice())
                            .map_err(de::Error::custom)?;
                        if !trailing.is_empty()
                            || postcard::to_allocvec(&value)
                                .map_err(de::Error::custom)?
                                .as_slice()
                                != body.as_slice()
                        {
                            return Err(de::Error::custom(
                                "category override subject body is noncanonical",
                            ));
                        }
                        SubjectKey::CategoryPermissionOverride {
                            category_id: value.0,
                            target: value.1,
                        }
                    }
                    24 => {
                        let body = next!(sequence, BoundedBytes<UNKNOWN_SUBJECT_BODY_BYTES>);
                        let bytes: [u8; 32] = body.as_slice().try_into().map_err(|_| {
                            de::Error::custom("join link subject body is not an id")
                        })?;
                        SubjectKey::JoinLink(RoomOperationId::from_bytes(bytes))
                    }
                    29 => {
                        let body = next!(sequence, BoundedBytes<UNKNOWN_SUBJECT_BODY_BYTES>);
                        let bytes: [u8; 32] = body
                            .as_slice()
                            .try_into()
                            .map_err(|_| de::Error::custom("thread subject body is not an id"))?;
                        SubjectKey::Thread(RoomOperationId::from_bytes(bytes))
                    }
                    31 => {
                        let body = next!(sequence, BoundedBytes<UNKNOWN_SUBJECT_BODY_BYTES>);
                        let bytes: [u8; 32] = body.as_slice().try_into().map_err(|_| {
                            de::Error::custom("onboarded subject body is not an id")
                        })?;
                        SubjectKey::Onboarded(RoomOperationId::from_bytes(bytes))
                    }
                    28 => {
                        let body = next!(sequence, BoundedBytes<UNKNOWN_SUBJECT_BODY_BYTES>);
                        let bytes: [u8; 32] = body
                            .as_slice()
                            .try_into()
                            .map_err(|_| de::Error::custom("sound subject body is not an id"))?;
                        SubjectKey::Sound(RoomOperationId::from_bytes(bytes))
                    }
                    27 => {
                        let body = next!(sequence, BoundedBytes<UNKNOWN_SUBJECT_BODY_BYTES>);
                        let (value, trailing): ((AccountId, DeviceId, u32), &[u8]) =
                            postcard::take_from_bytes(body.as_slice())
                                .map_err(de::Error::custom)?;
                        if !trailing.is_empty()
                            || postcard::to_allocvec(&value)
                                .map_err(de::Error::custom)?
                                .as_slice()
                                != body.as_slice()
                        {
                            return Err(de::Error::custom(
                                "device past subject body is noncanonical",
                            ));
                        }
                        SubjectKey::DevicePast {
                            account_id: value.0,
                            device_id: value.1,
                            device_generation: value.2,
                        }
                    }
                    tag => {
                        let body = next!(sequence, BoundedBytes<UNKNOWN_SUBJECT_BODY_BYTES>);
                        let body = UnknownSubjectBody::new(body.as_slice())
                            .ok_or_else(|| de::Error::custom("unknown subject body too large"))?;
                        SubjectKey::Unknown { tag, body }
                    }
                };
                Ok(key)
            }
        }
        deserializer.deserialize_tuple(2, SubjectVisitor)
    }
}

fn reject_zero_id(id: &[u8; 32]) -> Result<(), RoomScopedGovernanceShapeError> {
    if id == &[0; 32] {
        Err(RoomScopedGovernanceShapeError::ZeroIdentifier)
    } else {
        Ok(())
    }
}

/// A subject this record creates or updates (ADR 0055 plan slice S46j): the
/// subject, and the heads of it this write supersedes (design note 25, W2 keeps
/// at most [`GOVERNANCE_NAMED_IDS`] of them). Every device derives the
/// subject's clock from these heads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectWrite {
    pub subject: SubjectKey,
    /// The subject's heads this write supersedes.
    pub supersedes: BoundedVec<RoomOperationId, GOVERNANCE_NAMED_IDS>,
}

/// A subject a rule consults without writing it -- `MEMBER(target)` for a
/// rejoin invite, `ADMIN(incarnation)` for a privileged subject, or
/// `ASSIGN(own incarnation, role)` for self-escalation (ADR 0055 plan slice
/// S46j): the subject, and the heads of it this read names as seen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectRead {
    pub subject: SubjectKey,
    /// The subject's heads this read names as seen.
    pub seen: BoundedVec<RoomOperationId, GOVERNANCE_NAMED_IDS>,
}

impl SubjectWrite {
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        self.subject.validate_shape()?;
        validate_named_ids(self.supersedes.as_slice())
    }
}

impl SubjectRead {
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        self.subject.validate_shape()?;
        validate_named_ids(self.seen.as_slice())
    }
}

/// Named record ids are nonzero and kept strictly ascending: a canonical
/// set, like `causal_parents` (`room_scoped_operation.rs`) and observed bans
/// (`room_scoped_control.rs`).
fn validate_named_ids(ids: &[RoomOperationId]) -> Result<(), RoomScopedGovernanceShapeError> {
    if ids.iter().any(|id| id.as_bytes() == &[0; 32]) {
        return Err(RoomScopedGovernanceShapeError::ZeroIdentifier);
    }
    if ids.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(RoomScopedGovernanceShapeError::UnsortedIds);
    }
    Ok(())
}

/// A governance record's header (ADR 0055 plan slice S46j): the subjects it
/// writes and reads, and the named authority its author acts under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceHeader {
    /// The subjects this record creates or updates: at most three; an
    /// acceptance writes `MEMBER(target)` and `INVITE(id)`. A write of a
    /// subject keyed by the record's own id is left out (see the module
    /// documentation).
    pub writes: BoundedVec<SubjectWrite, GOVERNANCE_HEADER_WRITES>,
    /// The subjects a rule consults without writing them.
    pub reads: BoundedVec<SubjectRead, GOVERNANCE_HEADER_READS>,
    /// `[0]` is the author's ownership -- the genesis for its founder, or
    /// the transfer that made it owner (plan slice S38) -- or its own
    /// membership incarnation; later entries are the sources of the bits
    /// this record needs and, in a channel, its access source. Order here is
    /// positional and meaningful, unlike `supersedes` and `seen` above: it
    /// is never sorted. Empty for the genesis itself (see the module
    /// documentation).
    pub authority: BoundedVec<RoomOperationId, GOVERNANCE_NAMED_IDS>,
    /// This header's own extension region, nested inside the record (one zero
    /// byte when empty): a later header field is a new field here, never a new
    /// record kind.
    pub ext: OpaqueExtensions,
}

impl GovernanceHeader {
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        for authority_id in self.authority.as_slice() {
            reject_zero_id(authority_id.as_bytes())?;
        }
        for write in self.writes.as_slice() {
            write.validate_shape()?;
        }
        for read in self.reads.as_slice() {
            read.validate_shape()?;
        }
        if duplicate_subject(self.writes.as_slice().iter().map(|write| write.subject))
            || duplicate_subject(self.reads.as_slice().iter().map(|read| read.subject))
        {
            return Err(RoomScopedGovernanceShapeError::DuplicateSubject);
        }
        Ok(())
    }

    /// The unknown code of a subject this header, of a record of `kind`,
    /// writes or reads (see [`SubjectKey::unknown_code`]), a critical one
    /// first, if any. 0.0.2 does not know [`SpaceField::PersonalSounds`] and
    /// stores every record naming it as one it cannot apply. Only
    /// `SPACE_PERSONAL_SOUNDS_SET` means the field here; a record of any
    /// other kind naming it stays unknown, so what 0.0.2 devices signed on
    /// top of it does not wait.
    #[must_use]
    pub fn unknown_subject(&self, kind: RoomScopedControlKind) -> Option<u16> {
        let sounds = SpaceField::PersonalSounds;
        let mut codes = self
            .writes
            .as_slice()
            .iter()
            .map(|write| write.subject)
            .chain(self.reads.as_slice().iter().map(|read| read.subject))
            .filter_map(|subject| {
                let foreign = kind != RoomScopedControlKind::SPACE_PERSONAL_SOUNDS_SET
                    && subject == SubjectKey::SpaceField(sounds);
                subject
                    .unknown_code()
                    .or_else(|| foreign.then(|| sounds.code()))
            });
        let first = codes.next()?;
        Some(if first % 2 == 1 {
            first
        } else {
            codes.find(|code| code % 2 == 1).unwrap_or(first)
        })
    }
}

/// What of a governance record this build does not know (P-FORWARD-COMPAT
/// slice 4): its action, as the codec reports it, or a subject its header
/// names, by [`SubjectKey::unknown_code`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownGovernancePart {
    Action(UnknownPart),
    /// A critical field of the header's own extension region, this build not
    /// knowing the field.
    Header(u16),
    Subject(u16),
}

impl UnknownGovernancePart {
    /// Whether a build that meets it stops managing the Space: an odd code or
    /// a critical field (P-FORWARD-COMPAT D2). An ignorable one goes no
    /// further than the record's own lack of effect.
    #[must_use]
    pub const fn is_critical(self) -> bool {
        match self {
            Self::Action(part) => part.is_critical(),
            Self::Header(_) => true,
            Self::Subject(code) => code % 2 == 1,
        }
    }
}

fn duplicate_subject(subjects: impl Iterator<Item = SubjectKey>) -> bool {
    let subjects: Vec<SubjectKey> = subjects.collect();
    subjects
        .iter()
        .enumerate()
        .any(|(index, subject)| subjects[index + 1..].contains(subject))
}

/// A GOVERNANCE operation's body (ADR 0055 plan slices S46j and S46m): its
/// header, required, and today's action unchanged. `MAX_BODY_BYTES` reuses
/// `ROOM_OPERATION_BODY_BYTES` directly: this is exactly a GOVERNANCE
/// operation's `operation_body`, so it shares that ceiling rather than
/// stating a second one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceRecord {
    pub header: GovernanceHeader,
    pub action: RoomScopedControlAction,
}

impl GovernanceRecord {
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        self.header.validate_shape()?;
        self.action
            .validate_shape()
            .map_err(|_| RoomScopedGovernanceShapeError::InvalidAction)
    }

    /// The record's action decoded: [`DecodedRoomScopedControlAction::Unknown`]
    /// when this build does not know its kind, a value or a critical field of
    /// its body, or a subject its header names (P-FORWARD-COMPAT slice 4), a
    /// critical part first. Any other decode failure is malformed.
    pub fn decode_action(&self) -> Result<DecodedRoomScopedControlAction, CanonicalWireError> {
        let unknown = |part: UnknownGovernancePart| {
            DecodedRoomScopedControlAction::Unknown(RoomScopedUnknownAction {
                kind: self.action.kind,
                part,
            })
        };
        if let Some(field) = self.header.ext.unknown_critical() {
            return Ok(unknown(UnknownGovernancePart::Header(field)));
        }
        if let Some(field) = self.action.ext.unknown_critical() {
            return Ok(unknown(UnknownGovernancePart::Action(
                UnknownPart::CriticalField(field),
            )));
        }
        let subject = self
            .header
            .unknown_subject(self.action.kind)
            .map(UnknownGovernancePart::Subject);
        match self.action.decode() {
            Ok(decoded) => Ok(subject.map_or(decoded, unknown)),
            Err(CanonicalWireError::Unknown(part)) => {
                let action = UnknownGovernancePart::Action(part);
                Ok(unknown(match subject {
                    Some(subject) if !action.is_critical() => subject,
                    _ => action,
                }))
            }
            Err(error) => Err(error),
        }
    }
}

/// Decodes a GOVERNANCE operation's body as its [`GovernanceRecord`] (ADR
/// 0055 plan slice S46m): the operation's integrity, its kind, and the
/// record's canonical shape, header and action. What the action names is
/// checked by [`crate::room_scoped_control::decode_room_scoped_control_action`],
/// and what the header names by the evaluator.
pub fn decode_governance_record(
    operation: &SignedRoomScopedOperation,
) -> Result<GovernanceRecord, RoomScopedControlDecodeError> {
    operation
        .validate_integrity()
        .map_err(|_| RoomScopedControlDecodeError::InvalidEnvelope)?;
    let body = &operation.unsigned.id_body;
    if body.operation_kind != RoomOperationKind::GOVERNANCE {
        return Err(RoomScopedControlDecodeError::InvalidEnvelope);
    }
    Ok(decode_governance_record_body(
        body.operation_body.as_slice(),
    )?)
}

/// Decodes a GOVERNANCE operation's body as its [`GovernanceRecord`]. A
/// critical field of the record's own region this build does not know still
/// reads, canonical, as an opaque record (P-FORWARD-COMPAT slice 4), which
/// [`GovernanceRecord::decode_action`] reports.
pub fn decode_governance_record_body(bytes: &[u8]) -> Result<GovernanceRecord, CanonicalWireError> {
    match decode_canonical_body::<GovernanceRecord>(bytes) {
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(_))) => {
            // The canonical encoding leaves an empty trailing region off, so a
            // body ending where the action's region would begin still reads.
            let record: GovernanceRecord = match postcard::from_bytes(bytes) {
                Ok(record) => record,
                Err(postcard::Error::DeserializeUnexpectedEnd) => {
                    let mut restored = bytes.to_vec();
                    restored.push(0);
                    postcard::from_bytes(&restored).map_err(CanonicalWireError::Decode)?
                }
                Err(error) => return Err(CanonicalWireError::Decode(error)),
            };
            crate::codec::validate_nested_body_size(&record.header)?;
            if crate::codec::encode_canonical_body_opaque(&record)? != bytes {
                return Err(CanonicalWireError::NonCanonical);
            }
            Ok(record)
        }
        result => result,
    }
}

/// Inputs to one device chain's [`ChainRef`] (ADR 0055 plan slice S46j): the
/// scope the chain writes in, the account and device that own it, and the
/// device generation -- domain-separated so a chain ref cannot collide
/// across scopes, accounts, devices or generations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedChainRefIdBody {
    pub version: WireVersion,
    pub scope: RoomScopeIdBody,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

impl RoomScopedChainRefIdBody {
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        self.scope
            .validate_shape()
            .map_err(|_| RoomScopedGovernanceShapeError::InvalidScope)?;
        reject_zero_id(self.account_id.as_bytes())?;
        reject_zero_id(self.device_id.as_bytes())?;
        if self.device_generation == 0 {
            return Err(RoomScopedGovernanceShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Derives a device chain's [`ChainRef`] (ADR 0055 plan slice S46j): BLAKE3
/// derive-key `"hub.room-scoped-chain-ref.v1"` over the canonical
/// [`RoomScopedChainRefIdBody`].
pub fn derive_room_scoped_chain_ref(
    body: &RoomScopedChainRefIdBody,
) -> Result<ChainRef, CanonicalWireError> {
    Ok(ChainRef::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomScopedChainRef.as_str(),
        &encode_canonical_body(body)?,
    )))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopedGovernanceShapeError {
    #[error("zero governance identifier")]
    ZeroIdentifier,
    #[error("named record ids must be nonzero and strictly ascending")]
    UnsortedIds,
    #[error("a governance header names the same subject twice")]
    DuplicateSubject,
    #[error("invalid room scope")]
    InvalidScope,
    #[error("invalid governance action")]
    InvalidAction,
    #[error("a word-filter page subject is past the last page")]
    InvalidWordFilterPage,
    #[error("an unknown subject carries a tag this build knows")]
    UnknownSubjectTag,
}

canonical_body!(
    SubjectKey,
    "governance-subject-key-v1",
    SUBJECT_KEY_BYTES,
    SubjectKey::validate_shape
);
canonical_body!(
    SubjectWrite,
    "governance-subject-write-v1",
    SUBJECT_WRITE_BYTES,
    SubjectWrite::validate_shape
);
canonical_body!(
    SubjectRead,
    "governance-subject-read-v1",
    SUBJECT_READ_BYTES,
    SubjectRead::validate_shape
);
canonical_body!(
    GovernanceHeader,
    "governance-header-v1",
    GOVERNANCE_HEADER_BODY_BYTES,
    GovernanceHeader::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
impl private::Sealed for GovernanceRecord {}
impl CanonicalBody for GovernanceRecord {
    const BODY_NAME: &'static str = "governance-record-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_OPERATION_BODY_BYTES;
    /// The action's region ends the record, so it is the record's own
    /// (P-SPACE-AUTHZ): its anchor and its statement-free flag.
    ///
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = ROOM_SCOPED_CONTROL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.action.ext)
    }

    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        validate_nested_body(&self.header)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        GovernanceRecord::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room-scoped governance value"))
    }
}
canonical_body!(
    RoomScopedChainRefIdBody,
    "room-scoped-chain-ref-id-body-v1",
    ROOM_SCOPED_CHAIN_REF_ID_BODY_BYTES,
    RoomScopedChainRefIdBody::validate_shape
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bounded::BoundedVec,
        ids::RoomOperationId,
        room_scoped_control::{
            DecodedRoomScopedControlAction, RoomScopedControlAction, RoomSpaceArchivedAction,
        },
        wire::WireVersion,
    };

    fn record_with_header_field(field: u16) -> GovernanceRecord {
        let mut header = GovernanceHeader {
            writes: BoundedVec::new(vec![]).unwrap(),
            reads: BoundedVec::new(vec![]).unwrap(),
            authority: BoundedVec::new(vec![RoomOperationId::from_bytes([0x31; 32])]).unwrap(),
            ext: Default::default(),
        };
        header.ext.unknown.push(field, vec![0x2a]);
        GovernanceRecord {
            header,
            action: RoomScopedControlAction::space_archived(&RoomSpaceArchivedAction {
                version: WireVersion::new(),
                ext: Default::default(),
            })
            .unwrap(),
        }
    }

    #[test]
    fn a_critical_header_field_is_a_critical_unknown_record_not_an_undecodable_body() {
        let record = record_with_header_field(1);
        let bytes = crate::codec::encode_canonical_body_opaque(&record).unwrap();
        let decoded = decode_governance_record_body(&bytes)
            .expect("a critical header field still reads as an opaque record");
        assert_eq!(decoded, record);
        assert!(matches!(
            decoded.decode_action(),
            Ok(DecodedRoomScopedControlAction::Unknown(unknown))
                if unknown.part == UnknownGovernancePart::Header(1)
                    && unknown.part.is_critical()
        ));
    }

    #[test]
    fn an_ignorable_header_field_leaves_the_action_known() {
        let record = record_with_header_field(2);
        let bytes = encode_canonical_body(&record).unwrap();
        let decoded = decode_governance_record_body(&bytes)
            .expect("an even header field is kept and ignored");
        assert_eq!(decoded, record);
        assert!(matches!(
            decoded.decode_action(),
            Ok(DecodedRoomScopedControlAction::SpaceArchived(_))
        ));
    }
}
