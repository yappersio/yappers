//! Private relationship policies and deterministic overflow witnesses.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, UnknownPart,
        decode_canonical_body, private,
    },
    ids::{AccountId, FriendRequestId, OperationId, RelationshipEventId},
    limits::{
        PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES, RELATIONSHIP_CAUSAL_PARENTS,
        RELATIONSHIP_POLICY_PAYLOAD_BYTES, RELATIONSHIP_RETIRED_INCARNATIONS,
        SMALL_EXTENSION_BYTES,
    },
    wire::{PrivateRelationshipPolicyCode, WireVersion},
};

pub type PrivateOperationParents = BoundedVec<OperationId, RELATIONSHIP_CAUSAL_PARENTS>;
pub type PrivateRelationshipParents = BoundedVec<RelationshipEventId, RELATIONSHIP_CAUSAL_PARENTS>;
pub type PrivateRelationshipPolicyBody = BoundedBytes<PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateRelationshipPolicyPayload {
    pub version: WireVersion,
    pub policy_kind: PrivateRelationshipPolicyCode,
    pub operation_parents: PrivateOperationParents,
    pub relationship_parents: PrivateRelationshipParents,
    pub body: PrivateRelationshipPolicyBody,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestIgnored {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_event_id: RelationshipEventId,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactBlocked {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub request_id: Option<FriendRequestId>,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactUnblocked {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub blocked_operation_id: OperationId,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestExpired {
    pub version: WireVersion,
    pub request_id: FriendRequestId,
    pub peer_account: AccountId,
    pub requested_event_id: RelationshipEventId,
    pub ignored_operation_id: Option<OperationId>,
    pub ext: crate::codec::OpaqueExtensions,
}

/// L11: the relationship incarnations one RETIRE retires.
pub type RetiredIncarnations = BoundedVec<RelationshipEventId, RELATIONSHIP_RETIRED_INCARNATIONS>;

crate::codec::extensions! {
    /// L11: the RETIRE extension fields this build knows.
    pub struct RelationshipRetiredExtensions {
        /// The incarnations this RETIRE retires, strictly sorted, at least one. Required and
        /// critical (odd): the account's retired set is their union, which drops and deletes
        /// every record of them on every holder.
        1 => incarnations: RetiredIncarnations,
    }
}

/// Retirement names the current heads of the incarnations it retires, in both directions, in
/// the enclosing policy's relationship parents. The body carries no second head vector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipRetired {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub ext: RelationshipRetiredExtensions,
}

impl RelationshipRetired {
    /// A RETIRE of `incarnations` (sorted and deduplicated here) of the pair with `peer_account`.
    pub fn new(
        peer_account: AccountId,
        incarnations: impl IntoIterator<Item = RelationshipEventId>,
    ) -> Result<Self, crate::bounded::LimitError> {
        let incarnations: std::collections::BTreeSet<_> = incarnations.into_iter().collect();
        Ok(Self {
            version: WireVersion::new(),
            peer_account,
            ext: RelationshipRetiredExtensions {
                incarnations: Some(BoundedVec::new(incarnations.into_iter().collect())?),
                ..RelationshipRetiredExtensions::default()
            },
        })
    }

    /// The incarnations this RETIRE retires; empty only on an invalid body.
    #[must_use]
    pub fn incarnations(&self) -> &[RelationshipEventId] {
        self.ext
            .incarnations
            .as_ref()
            .map_or(&[][..], BoundedVec::as_slice)
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipPolicyError> {
        if self.peer_account.as_bytes() == &[0; 32] {
            return Err(RelationshipPolicyError::ZeroPeerAccount);
        }
        let incarnations = self.incarnations();
        if incarnations.is_empty()
            || !strictly_sorted(incarnations)
            || incarnations
                .iter()
                .any(|incarnation| incarnation.as_bytes() == &[0; 32])
        {
            return Err(RelationshipPolicyError::InvalidRetiredIncarnations);
        }
        Ok(())
    }
}

impl PrivateRelationshipPolicyPayload {
    pub fn validate_shape(&self) -> Result<(), RelationshipPolicyError> {
        if !strictly_sorted(self.operation_parents.as_slice())
            || !strictly_sorted(self.relationship_parents.as_slice())
        {
            return Err(RelationshipPolicyError::ParentsNotSortedUnique);
        }
        let bytes = self.body.as_slice();
        if self.policy_kind == PrivateRelationshipPolicyCode::IGNORE {
            let body = decode_canonical_body::<RequestIgnored>(bytes)
                .map_err(|_| RelationshipPolicyError::InvalidSelectedBody)?;
            require_relationship_parent(self, body.requested_event_id)
        } else if self.policy_kind == PrivateRelationshipPolicyCode::BLOCK {
            decode_canonical_body::<ContactBlocked>(bytes)
                .map(|_| ())
                .map_err(|_| RelationshipPolicyError::InvalidSelectedBody)
        } else if self.policy_kind == PrivateRelationshipPolicyCode::UNBLOCK {
            let body = decode_canonical_body::<ContactUnblocked>(bytes)
                .map_err(|_| RelationshipPolicyError::InvalidSelectedBody)?;
            require_operation_parent(self, body.blocked_operation_id)
        } else if self.policy_kind == PrivateRelationshipPolicyCode::EXPIRE {
            let body = decode_canonical_body::<RequestExpired>(bytes)
                .map_err(|_| RelationshipPolicyError::InvalidSelectedBody)?;
            require_relationship_parent(self, body.requested_event_id)?;
            if let Some(operation_id) = body.ignored_operation_id {
                require_operation_parent(self, operation_id)?;
            }
            Ok(())
        } else if self.policy_kind == PrivateRelationshipPolicyCode::RETIRE {
            if !self.operation_parents.is_empty() || self.relationship_parents.is_empty() {
                return Err(RelationshipPolicyError::InvalidRetirementParents);
            }
            decode_canonical_body::<RelationshipRetired>(bytes)
                .map(|_| ())
                .map_err(|error| match error {
                    CanonicalWireError::Unknown(part) => {
                        RelationshipPolicyError::UnknownSelectedBody(part)
                    }
                    _ => RelationshipPolicyError::InvalidSelectedBody,
                })
        } else {
            Err(RelationshipPolicyError::UnknownPolicyKind(
                self.policy_kind.code(),
            ))
        }
    }
}

fn require_operation_parent(
    payload: &PrivateRelationshipPolicyPayload,
    id: OperationId,
) -> Result<(), RelationshipPolicyError> {
    payload
        .operation_parents
        .as_slice()
        .binary_search(&id)
        .map(|_| ())
        .map_err(|_| RelationshipPolicyError::MissingTypedParent)
}

fn require_relationship_parent(
    payload: &PrivateRelationshipPolicyPayload,
    id: RelationshipEventId,
) -> Result<(), RelationshipPolicyError> {
    payload
        .relationship_parents
        .as_slice()
        .binary_search(&id)
        .map(|_| ())
        .map_err(|_| RelationshipPolicyError::MissingTypedParent)
}

fn strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelationshipPolicyError {
    #[error("private relationship policy kind {0} is unknown")]
    UnknownPolicyKind(u16),
    #[error("private relationship policy selected body is unknown: {0:?}")]
    UnknownSelectedBody(UnknownPart),
    #[error("retirement requires no operation parents and one to 32 relationship parents")]
    InvalidRetirementParents,
    #[error("retirement peer account must be nonzero")]
    ZeroPeerAccount,
    #[error("retirement must name one or more sorted, unique, nonzero incarnations")]
    InvalidRetiredIncarnations,
    #[error("private relationship parents must be strictly sorted and unique")]
    ParentsNotSortedUnique,
    #[error("private relationship policy body does not match its kind")]
    InvalidSelectedBody,
    #[error("private relationship policy is missing a typed parent")]
    MissingTypedParent,
}

impl private::Sealed for PrivateRelationshipPolicyPayload {}
impl CanonicalBody for PrivateRelationshipPolicyPayload {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "private-relationship-policy-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = RELATIONSHIP_POLICY_PAYLOAD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        PrivateRelationshipPolicyPayload::validate_shape(self).map_err(|error| match error {
            RelationshipPolicyError::UnknownPolicyKind(code) => CanonicalShapeError::unknown(code),
            RelationshipPolicyError::UnknownSelectedBody(part) => {
                CanonicalShapeError::from_unknown(part)
            }
            _ => CanonicalShapeError::new("invalid private-relationship-policy-v1"),
        })
    }
}

impl private::Sealed for RelationshipRetired {}
impl CanonicalBody for RelationshipRetired {
    const BODY_NAME: &'static str = "relationship-retired-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RelationshipRetired::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid relationship-retired-v1"))
    }
}
canonical_body!(
    RequestIgnored,
    "request-ignored-v1",
    PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES + crate::limits::SMALL_EXTENSION_BYTES
; ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    ContactBlocked,
    "contact-blocked-v1",
    PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES + crate::limits::SMALL_EXTENSION_BYTES
; ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    ContactUnblocked,
    "contact-unblocked-v1",
    PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES + crate::limits::SMALL_EXTENSION_BYTES
; ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    RequestExpired,
    "request-expired-v1",
    PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES + crate::limits::SMALL_EXTENSION_BYTES
; ext = crate::limits::SMALL_EXTENSION_BYTES
);
