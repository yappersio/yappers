use super::*;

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

pub(super) fn validate_chain_cutoffs(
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

/// The top of one chain of a removed device a sibling knew in a Space (ADR 0062 R3): the
/// chain's scope, named by its id so a member that does not read the channel learns nothing of
/// it, its last `author_seq` the sibling held and that operation's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomDevicePastTop {
    pub scope_id: RoomScopeId,
    pub author_seq: u64,
    pub operation_id: RoomOperationId,
}

/// `DEVICE_PAST_FIXED`, in the Space scope (ADR 0062 R3): another active device of
/// `subject_account_id` fixes the past of its removed `device_id` at `device_generation` in this
/// Space. `tops` name, strictly ascending by scope id, the last record of each of the device's
/// chains the author held when it learned of the removal -- the Space scope's, channel scopes'
/// and writer lanes' alike; a chain with no top keeps nothing (fail-closed). A record of the
/// device keeps its effect only at or below a top a first fix names -- one that had seen no other
/// fix of the device; a later fix keeps nothing new.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomDevicePastFixedAction {
    pub version: WireVersion,
    pub subject_account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub tops: BoundedVec<RoomDevicePastTop, ROOM_DEVICE_PAST_TOPS>,
    pub ext: OpaqueExtensions,
}

impl RoomDevicePastFixedAction {
    /// Nonzero identifiers and generation; tops strictly ascending by scope, each with a
    /// nonzero operation and a position of at least 1.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.subject_account_id.as_bytes() == &[0; 32]
            || self.device_id.as_bytes() == &[0; 32]
            || self.device_generation == 0
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        let tops = self.tops.as_slice();
        if tops.iter().any(|top| {
            top.author_seq == 0
                || top.operation_id.as_bytes() == &[0; 32]
                || top.scope_id.as_bytes() == &[0; 32]
        }) || tops
            .windows(2)
            .any(|pair| pair[0].scope_id >= pair[1].scope_id)
        {
            return Err(RoomScopedControlShapeError::InvalidChainCutoffs);
        }
        Ok(())
    }

    /// The top this fix names for the chain in `scope_id`, if any.
    #[must_use]
    pub fn top(&self, scope_id: RoomScopeId) -> Option<&RoomDevicePastTop> {
        let tops = self.tops.as_slice();
        tops.binary_search_by(|top| top.scope_id.cmp(&scope_id))
            .ok()
            .map(|index| &tops[index])
    }
}

/// Whom one channel access grant names (ADR 0055 plan slice S34c, owner
/// decision 32): one membership incarnation of a member -- its
/// `TARGET_INVITE_ACCEPTED`, the Space genesis for the owner -- with which the
/// grant ends, every holder of a role, or every member. Manually tagged with
/// the codes 1, 2 and 3 followed by the variant's own fields, the shape
/// `RoomScopedAttachmentPermitResult` already uses. The tag is open
/// (P-FORWARD-COMPAT D3): the variant's fields sit inside the action's core,
/// of a length only the build knowing the tag can tell, so
/// [`RoomChannelAccessGrantedAction::decode`] reads the tag ahead of them and
/// reports a grant naming one this build does not know as unknown.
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
    /// Whether this build knows the grantee `tag`.
    #[must_use]
    pub const fn is_known_tag(tag: u16) -> bool {
        matches!(tag, 1..=3)
    }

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
                    // Read ahead by `RoomChannelAccessGrantedAction::decode`.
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

impl RoomChannelAccessGrantedAction {
    /// Decodes a grant's canonical body. A grant whose canonical version and grantee tag lead
    /// its body, the tag one this build does not know, is
    /// [`CanonicalWireError::Unknown`]: what follows the tag is that grantee's, unreadable here.
    pub fn decode(bytes: &[u8]) -> Result<Self, CanonicalWireError> {
        if bytes.len() <= <Self as CanonicalBody>::MAX_BODY_BYTES
            && let Ok(((version, tag), _)) = postcard::take_from_bytes::<(WireVersion, u16)>(bytes)
            && !RoomChannelAccessGrantee::is_known_tag(tag)
            && postcard::to_allocvec(&(version, tag)).is_ok_and(|lead| bytes.starts_with(&lead))
        {
            return Err(CanonicalWireError::Unknown(UnknownPart::Kind(tag)));
        }
        decode_canonical_body(bytes)
    }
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
