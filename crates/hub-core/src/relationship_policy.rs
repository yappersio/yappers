//! Private relationship policies and deterministic overflow witnesses.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        UnknownPart, decode_canonical_body, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, FriendRequestId, OperationId, RelationshipEventId},
    limits::{
        PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES, RELATIONSHIP_CAUSAL_PARENTS,
        RELATIONSHIP_LANE_OVERFLOW_EVENTS, RELATIONSHIP_POLICY_PAYLOAD_BYTES,
        RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS, SMALL_EXTENSION_BYTES,
    },
    wire::{PrivateRelationshipPolicyCode, WireVersion},
};

macro_rules! fixed_hash {
    ($name:ident) => {
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name([u8; 32]);

        impl $name {
            #[must_use]
            pub const fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }

            #[must_use]
            pub fn is_zero(self) -> bool {
                self.0 == [0; 32]
            }
        }
    };
}

fixed_hash!(RelationshipLaneOverflowWitnessHash);
fixed_hash!(RelationshipSelectorOverflowWitnessHash);

pub type PrivateOperationParents = BoundedVec<OperationId, RELATIONSHIP_CAUSAL_PARENTS>;
pub type PrivateRelationshipParents = BoundedVec<RelationshipEventId, RELATIONSHIP_CAUSAL_PARENTS>;
pub type PrivateRelationshipPolicyBody = BoundedBytes<PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES>;
pub type RelationshipLaneOverflowEventIds =
    BoundedVec<RelationshipEventId, RELATIONSHIP_LANE_OVERFLOW_EVENTS>;
pub type RelationshipSelectorOverflowSelectors =
    BoundedVec<RelationshipLaneAuthorSelector, RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS>;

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneOverflowed {
    pub version: WireVersion,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub witness_hash: RelationshipLaneOverflowWitnessHash,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipSelectorOverflowed {
    pub version: WireVersion,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub witness_hash: RelationshipSelectorOverflowWitnessHash,
    pub ext: crate::codec::OpaqueExtensions,
}

/// Retirement names the current heads of both directions in the enclosing
/// policy's relationship parents. The body carries no second head vector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipRetired {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub ext: OpaqueExtensions,
}

impl RelationshipRetired {
    pub fn validate_shape(&self) -> Result<(), RelationshipPolicyError> {
        if self.peer_account.as_bytes() == &[0; 32] {
            return Err(RelationshipPolicyError::ZeroPeerAccount);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RelationshipLaneAuthorSelector {
    pub device_id: DeviceId,
    pub device_generation: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneOverflowWitnessBody {
    pub version: WireVersion,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub event_ids: RelationshipLaneOverflowEventIds,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipSelectorOverflowWitnessBody {
    pub version: WireVersion,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub selectors: RelationshipSelectorOverflowSelectors,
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
        } else if self.policy_kind == PrivateRelationshipPolicyCode::LANE_OVERFLOW {
            decode_canonical_body::<RelationshipLaneOverflowed>(bytes)
                .map(|_| ())
                .map_err(|_| RelationshipPolicyError::InvalidSelectedBody)
        } else if self.policy_kind == PrivateRelationshipPolicyCode::SELECTOR_OVERFLOW {
            decode_canonical_body::<RelationshipSelectorOverflowed>(bytes)
                .map(|_| ())
                .map_err(|_| RelationshipPolicyError::InvalidSelectedBody)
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

impl RelationshipLaneAuthorSelector {
    pub fn validate_shape(&self) -> Result<(), RelationshipPolicyError> {
        if self.device_generation == 0 {
            return Err(RelationshipPolicyError::InvalidDeviceGeneration);
        }
        Ok(())
    }
}

impl RelationshipLaneOverflowWitnessBody {
    pub fn from_candidate(
        event_account: AccountId,
        peer_account: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        candidate_event_ids: &[RelationshipEventId],
    ) -> Result<Self, RelationshipPolicyError> {
        let mut ids = candidate_event_ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        if ids.len() < RELATIONSHIP_LANE_OVERFLOW_EVENTS {
            return Err(RelationshipPolicyError::CandidateDoesNotOverflow);
        }
        ids.truncate(RELATIONSHIP_LANE_OVERFLOW_EVENTS);
        let body = Self {
            version: WireVersion::new(),
            event_account,
            peer_account,
            device_id,
            device_generation,
            event_ids: RelationshipLaneOverflowEventIds::new(ids)
                .map_err(|_| RelationshipPolicyError::InvalidLaneWitnessSet)?,
        };
        body.validate_shape()?;
        Ok(body)
    }

    pub fn validate_candidate(
        &self,
        candidate_event_ids: &[RelationshipEventId],
    ) -> Result<(), RelationshipPolicyError> {
        let expected = Self::from_candidate(
            self.event_account,
            self.peer_account,
            self.device_id,
            self.device_generation,
            candidate_event_ids,
        )?;
        if &expected != self {
            return Err(RelationshipPolicyError::WitnessNotSmallestCandidateSet);
        }
        Ok(())
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipPolicyError> {
        validate_pair(self.event_account, self.peer_account)?;
        if self.device_generation == 0 {
            return Err(RelationshipPolicyError::InvalidDeviceGeneration);
        }
        if self.event_ids.len() != RELATIONSHIP_LANE_OVERFLOW_EVENTS
            || !strictly_sorted(self.event_ids.as_slice())
        {
            return Err(RelationshipPolicyError::InvalidLaneWitnessSet);
        }
        Ok(())
    }
}

impl RelationshipSelectorOverflowWitnessBody {
    pub fn from_candidate(
        event_account: AccountId,
        peer_account: AccountId,
        candidate_selectors: &[RelationshipLaneAuthorSelector],
    ) -> Result<Self, RelationshipPolicyError> {
        let mut selectors = candidate_selectors.to_vec();
        selectors.sort_unstable();
        selectors.dedup();
        if selectors.len() < RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS {
            return Err(RelationshipPolicyError::CandidateDoesNotOverflow);
        }
        selectors.truncate(RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS);
        let body = Self {
            version: WireVersion::new(),
            event_account,
            peer_account,
            selectors: RelationshipSelectorOverflowSelectors::new(selectors)
                .map_err(|_| RelationshipPolicyError::InvalidSelectorWitnessSet)?,
        };
        body.validate_shape()?;
        Ok(body)
    }

    pub fn validate_candidate(
        &self,
        candidate_selectors: &[RelationshipLaneAuthorSelector],
    ) -> Result<(), RelationshipPolicyError> {
        let expected =
            Self::from_candidate(self.event_account, self.peer_account, candidate_selectors)?;
        if &expected != self {
            return Err(RelationshipPolicyError::WitnessNotSmallestCandidateSet);
        }
        Ok(())
    }

    pub fn validate_shape(&self) -> Result<(), RelationshipPolicyError> {
        validate_pair(self.event_account, self.peer_account)?;
        if self.selectors.len() != RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS
            || !strictly_sorted(self.selectors.as_slice())
            || self
                .selectors
                .as_slice()
                .iter()
                .any(|selector| selector.validate_shape().is_err())
        {
            return Err(RelationshipPolicyError::InvalidSelectorWitnessSet);
        }
        Ok(())
    }
}

impl RelationshipLaneOverflowed {
    fn validate_shape(&self) -> Result<(), RelationshipPolicyError> {
        validate_pair(self.event_account, self.peer_account)?;
        if self.device_generation == 0 {
            return Err(RelationshipPolicyError::InvalidDeviceGeneration);
        }
        if self.witness_hash.is_zero() {
            return Err(RelationshipPolicyError::ZeroWitnessHash);
        }
        Ok(())
    }
}

impl RelationshipSelectorOverflowed {
    fn validate_shape(&self) -> Result<(), RelationshipPolicyError> {
        validate_pair(self.event_account, self.peer_account)?;
        if self.witness_hash.is_zero() {
            return Err(RelationshipPolicyError::ZeroWitnessHash);
        }
        Ok(())
    }
}

pub fn derive_relationship_lane_overflow_witness_hash(
    body: &RelationshipLaneOverflowWitnessBody,
) -> Result<RelationshipLaneOverflowWitnessHash, RelationshipPolicyError> {
    body.validate_shape()?;
    let bytes = encode_canonical_body(body).map_err(|_| RelationshipPolicyError::Encoding)?;
    let hash = RelationshipLaneOverflowWitnessHash::from_bytes(blake3::derive_key(
        IdentifierDomain::RelationshipLaneOverflowWitness.as_str(),
        &bytes,
    ));
    if hash.is_zero() {
        return Err(RelationshipPolicyError::ZeroWitnessHash);
    }
    Ok(hash)
}

pub fn derive_relationship_selector_overflow_witness_hash(
    body: &RelationshipSelectorOverflowWitnessBody,
) -> Result<RelationshipSelectorOverflowWitnessHash, RelationshipPolicyError> {
    body.validate_shape()?;
    let bytes = encode_canonical_body(body).map_err(|_| RelationshipPolicyError::Encoding)?;
    let hash = RelationshipSelectorOverflowWitnessHash::from_bytes(blake3::derive_key(
        IdentifierDomain::RelationshipSelectorOverflowWitness.as_str(),
        &bytes,
    ));
    if hash.is_zero() {
        return Err(RelationshipPolicyError::ZeroWitnessHash);
    }
    Ok(hash)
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

fn validate_pair(account: AccountId, peer: AccountId) -> Result<(), RelationshipPolicyError> {
    if account == peer {
        return Err(RelationshipPolicyError::OwnerEqualsPeer);
    }
    Ok(())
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
    #[error("private relationship parents must be strictly sorted and unique")]
    ParentsNotSortedUnique,
    #[error("private relationship policy body does not match its kind")]
    InvalidSelectedBody,
    #[error("private relationship policy is missing a typed parent")]
    MissingTypedParent,
    #[error("relationship policy owner must differ from peer")]
    OwnerEqualsPeer,
    #[error("relationship lane selector generation must be nonzero")]
    InvalidDeviceGeneration,
    #[error("lane overflow witness requires exactly 65 sorted unique event ids")]
    InvalidLaneWitnessSet,
    #[error("selector overflow witness requires exactly 33 sorted unique selectors")]
    InvalidSelectorWitnessSet,
    #[error("relationship overflow witness hash must be nonzero")]
    ZeroWitnessHash,
    #[error("relationship overflow witness encoding failed")]
    Encoding,
    #[error("relationship overflow candidate does not cross its denial threshold")]
    CandidateDoesNotOverflow,
    #[error("relationship overflow witness is not the smallest candidate subset")]
    WitnessNotSmallestCandidateSet,
}

impl private::Sealed for PrivateRelationshipPolicyPayload {}
impl CanonicalBody for PrivateRelationshipPolicyPayload {
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "private-relationship-policy-v1";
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
    const MAX_BODY_BYTES: usize = PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RelationshipRetired::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("retirement peer account must be nonzero"))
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
canonical_body!(
    RelationshipLaneOverflowed,
    "relationship-lane-overflowed-v1",
    PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES + crate::limits::SMALL_EXTENSION_BYTES,
    RelationshipLaneOverflowed::validate_shape
; ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    RelationshipSelectorOverflowed,
    "relationship-selector-overflowed-v1",
    PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES + crate::limits::SMALL_EXTENSION_BYTES,
    RelationshipSelectorOverflowed::validate_shape
; ext = crate::limits::SMALL_EXTENSION_BYTES
);

canonical_body!(
    RelationshipLaneOverflowWitnessBody,
    "relationship-lane-overflow-witness-body-v1",
    RELATIONSHIP_POLICY_PAYLOAD_BYTES,
    RelationshipLaneOverflowWitnessBody::validate_shape
);
canonical_body!(
    RelationshipSelectorOverflowWitnessBody,
    "relationship-selector-overflow-witness-body-v1",
    RELATIONSHIP_POLICY_PAYLOAD_BYTES,
    RelationshipSelectorOverflowWitnessBody::validate_shape
);
