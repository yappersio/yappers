//! The room-scoped governance record header (ADR 0055 plan slice S46j).
//!
//! Wire types only. The GOVERNANCE body's header is optional: absent means
//! today's record, decoded exactly as before this slice; every constructor
//! before plan slice S46m builds [`GovernanceRecord::without_header`]. S46m
//! makes the header required and wires admission through it; plan slice
//! S46k adds the evaluator that judges a record's named subjects, clocks
//! and authority against the store. Neither lives here: this module only
//! encodes, decodes and shape-checks the header's own fields.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{
        AccountId, ChainRef, ChannelKeyEpochId, DeviceId, RoomCategoryId, RoomChannelId,
        RoomOperationId,
    },
    limits::{
        GOVERNANCE_HEADER_BODY_BYTES, GOVERNANCE_HEADER_READS, GOVERNANCE_HEADER_WRITES,
        GOVERNANCE_NAMED_IDS, ROOM_OPERATION_BODY_BYTES, ROOM_SCOPED_CHAIN_REF_ID_BODY_BYTES,
        SUBJECT_CLOCK_BYTES, SUBJECT_CLOCK_ENTRIES, SUBJECT_KEY_BYTES, SUBJECT_READ_BYTES,
        SUBJECT_WRITE_BYTES,
    },
    room_scope::RoomScopeIdBody,
    room_scoped_control::{RoomChannelAccessGrantee, RoomScopedControlAction},
    wire::WireVersion,
};

/// The Space setting a [`SubjectKey::SpaceField`] subject names (ADR 0055
/// plan slice S46j): `SPACE_UPDATED` writes `Name`, `SPACE_AVATAR_SET`
/// writes `Avatar`, `SPACE_JOIN_POLICY_SET` writes `JoinPolicy`, and
/// `SPACE_HISTORY_POLICY_SET` writes `HistoryPolicy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpaceField {
    Name,
    Avatar,
    JoinPolicy,
    HistoryPolicy,
}

/// The channel setting a [`SubjectKey::ChannelField`] subject names (ADR
/// 0055 plan slice S46j): `CHANNEL_UPDATED` writes `Name` and/or `Topic`,
/// and `CHANNEL_PLACEMENT_SET` writes `Placement`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelField {
    Name,
    Topic,
    Placement,
}

/// Every subject kind a room-scoped governance record can name (ADR 0055
/// plan slice S46j). Declaration order here is the wire tag order only; it
/// carries no meaning, and `SubjectKey` derives no `Ord`. Matching an
/// unrecognized tag fails to decode before any shape check runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// `ROUTE(account, incarnation)`: an account's hosted mailbox route.
    Route {
        account_id: AccountId,
        membership_operation_id: RoomOperationId,
    },
    /// `DEVICE(account, device, generation)`: one device loss.
    Device {
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    },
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
    /// `RECORD(loss, channel, subject)`: one channel's `REVOCATION_CUTOFF`
    /// record for one loss and one subject account.
    Record {
        loss_operation_id: RoomOperationId,
        channel_id: RoomChannelId,
        subject_account_id: AccountId,
    },
    /// `PIN(channel, message)`: one pinned message, keyed by the pinned
    /// message's create operation id.
    Pin {
        channel_id: RoomChannelId,
        message_create_operation_id: RoomOperationId,
    },
}

impl SubjectKey {
    /// Every named identifier is nonzero. Does not check that the subject
    /// matches the action it accompanies -- the evaluator does (plan slice
    /// S46k).
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        match self {
            Self::Space | Self::SpaceField(_) | Self::SpaceArchived => Ok(()),
            Self::Member(account_id) => reject_zero_id(account_id.as_bytes()),
            Self::Invite(invite_operation_id) => reject_zero_id(invite_operation_id.as_bytes()),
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
            Self::Route {
                account_id,
                membership_operation_id,
            } => {
                reject_zero_id(account_id.as_bytes())?;
                reject_zero_id(membership_operation_id.as_bytes())
            }
            Self::Device {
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
            Self::Record {
                loss_operation_id,
                channel_id,
                subject_account_id,
            } => {
                reject_zero_id(loss_operation_id.as_bytes())?;
                reject_zero_id(channel_id.as_bytes())?;
                reject_zero_id(subject_account_id.as_bytes())
            }
            Self::Pin {
                channel_id,
                message_create_operation_id,
            } => {
                reject_zero_id(channel_id.as_bytes())?;
                reject_zero_id(message_create_operation_id.as_bytes())
            }
        }
    }
}

fn reject_zero_id(id: &[u8; 32]) -> Result<(), RoomScopedGovernanceShapeError> {
    if id == &[0; 32] {
        Err(RoomScopedGovernanceShapeError::ZeroIdentifier)
    } else {
        Ok(())
    }
}

/// One subject's version vector (ADR 0055 plan slice S46j): one entry per
/// device chain that has written the subject, kept ascending by
/// [`ChainRef`], each paired with the chain's `author_seq` at that write --
/// its dot for this subject.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectClock {
    pub entries: BoundedVec<(ChainRef, u64), SUBJECT_CLOCK_ENTRIES>,
    /// Set when the writer left out entries because the complete clock
    /// would have overflowed the operation body. An omitted entry and one
    /// that is genuinely absent -- a chain that never wrote this subject --
    /// look the same on their own; this flag is what tells the two apart.
    /// When `false`, every chain that ever wrote the subject has an entry,
    /// and a receiver's check that this record's clock equals the join of
    /// its superseded records' clocks plus its own dot applies in full.
    /// When `true`, the clock may be missing entries, that join check does
    /// not apply, and domination for an omitted chain instead falls back to
    /// the record's causal past (both the evaluator's job, plan slice
    /// S46k). The decoder accepts a clock with fewer entries than
    /// `SUBJECT_CLOCK_ENTRIES` either way.
    pub truncated: bool,
}

impl SubjectClock {
    /// Entries are kept strictly ascending by `ChainRef`; an out-of-order
    /// pair, including one repeated chain, is rejected.
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        if self
            .entries
            .as_slice()
            .windows(2)
            .any(|pair| pair[0].0 >= pair[1].0)
        {
            return Err(RoomScopedGovernanceShapeError::UnsortedClock);
        }
        Ok(())
    }
}

/// A subject this record creates or updates (ADR 0055 plan slice S46j).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectWrite {
    pub subject: SubjectKey,
    /// The subject's heads this write supersedes.
    pub supersedes: BoundedVec<RoomOperationId, GOVERNANCE_NAMED_IDS>,
    pub clock: SubjectClock,
}

/// A subject a rule consults without writing it -- `MEMBER(target)` for a
/// rejoin invite, `ADMIN(incarnation)` for a privileged subject, or
/// `ASSIGN(own incarnation, role)` for self-escalation (ADR 0055 plan slice
/// S46j).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectRead {
    pub subject: SubjectKey,
    /// The subject's heads this read names as seen.
    pub seen: BoundedVec<RoomOperationId, GOVERNANCE_NAMED_IDS>,
    pub clock: SubjectClock,
}

impl SubjectWrite {
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        self.subject.validate_shape()?;
        validate_named_ids(self.supersedes.as_slice())?;
        self.clock.validate_shape()
    }
}

impl SubjectRead {
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        self.subject.validate_shape()?;
        validate_named_ids(self.seen.as_slice())?;
        self.clock.validate_shape()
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
    /// The subjects this record creates or updates: one to three; an
    /// acceptance writes `MEMBER(target)` and `INVITE(id)`.
    pub writes: BoundedVec<SubjectWrite, GOVERNANCE_HEADER_WRITES>,
    /// The subjects a rule consults without writing them.
    pub reads: BoundedVec<SubjectRead, GOVERNANCE_HEADER_READS>,
    /// `[0]` is the genesis (the owner) or the author's own membership
    /// incarnation; later entries are the sources of the bits this record
    /// needs and, in a channel, its access source. Order here is
    /// positional and meaningful, unlike `supersedes` and `seen` above: it
    /// is never sorted.
    pub authority: BoundedVec<RoomOperationId, GOVERNANCE_NAMED_IDS>,
}

impl GovernanceHeader {
    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        if self.writes.is_empty() {
            return Err(RoomScopedGovernanceShapeError::EmptyWrites);
        }
        if self.authority.is_empty() {
            return Err(RoomScopedGovernanceShapeError::EmptyAuthority);
        }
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
}

fn duplicate_subject(subjects: impl Iterator<Item = SubjectKey>) -> bool {
    let subjects: Vec<SubjectKey> = subjects.collect();
    subjects
        .iter()
        .enumerate()
        .any(|(index, subject)| subjects[index + 1..].contains(subject))
}

/// A GOVERNANCE operation's body (ADR 0055 plan slice S46j): the optional
/// header this slice adds, and today's action unchanged. `MAX_BODY_BYTES`
/// reuses `ROOM_OPERATION_BODY_BYTES` directly: this is exactly a
/// GOVERNANCE operation's `operation_body`, so it shares that ceiling
/// rather than stating a second one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceRecord {
    pub header: Option<GovernanceHeader>,
    pub action: RoomScopedControlAction,
}

impl GovernanceRecord {
    /// Builds a record with no header: today's shape. Every constructor
    /// before plan slice S46m calls this one; S46m adds the ones that fill
    /// a real header and makes the header required.
    #[must_use]
    pub fn without_header(action: RoomScopedControlAction) -> Self {
        Self {
            header: None,
            action,
        }
    }

    pub fn validate_shape(&self) -> Result<(), RoomScopedGovernanceShapeError> {
        if let Some(header) = &self.header {
            header.validate_shape()?;
        }
        self.action
            .validate_shape()
            .map_err(|_| RoomScopedGovernanceShapeError::InvalidAction)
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
    #[error("a governance record must write at least one subject")]
    EmptyWrites,
    #[error("a governance record's named authority must not be empty")]
    EmptyAuthority,
    #[error("named record ids must be nonzero and strictly ascending")]
    UnsortedIds,
    #[error("a subject clock's entries must be strictly ascending by chain ref")]
    UnsortedClock,
    #[error("a governance header names the same subject twice")]
    DuplicateSubject,
    #[error("invalid room scope")]
    InvalidScope,
    #[error("invalid governance action")]
    InvalidAction,
}

macro_rules! canonical {
    ($body:ty, $name:literal, $limit:ident, $validate:ident) => {
        impl private::Sealed for $body {}
        impl CanonicalBody for $body {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                <$body>::$validate(self)
                    .map_err(|_| CanonicalShapeError::new("invalid room-scoped governance value"))
            }
        }
    };
}

canonical!(
    SubjectKey,
    "governance-subject-key-v1",
    SUBJECT_KEY_BYTES,
    validate_shape
);
canonical!(
    SubjectClock,
    "governance-subject-clock-v1",
    SUBJECT_CLOCK_BYTES,
    validate_shape
);
canonical!(
    SubjectWrite,
    "governance-subject-write-v1",
    SUBJECT_WRITE_BYTES,
    validate_shape
);
canonical!(
    SubjectRead,
    "governance-subject-read-v1",
    SUBJECT_READ_BYTES,
    validate_shape
);
canonical!(
    GovernanceHeader,
    "governance-header-v1",
    GOVERNANCE_HEADER_BODY_BYTES,
    validate_shape
);
canonical!(
    GovernanceRecord,
    "governance-record-v1",
    ROOM_OPERATION_BODY_BYTES,
    validate_shape
);
canonical!(
    RoomScopedChainRefIdBody,
    "room-scoped-chain-ref-id-body-v1",
    ROOM_SCOPED_CHAIN_REF_ID_BODY_BYTES,
    validate_shape
);
