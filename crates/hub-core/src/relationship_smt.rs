//! Canonical relationship lane-map commitments over maintained sparse Merkle trees.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sparse_merkle_tree::{
    H256, MerkleProof, SparseMerkleTree,
    default_store::DefaultStore,
    merge::MergeValue,
    traits::{Hasher, Value},
};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBodyV1, CanonicalShapeError, private},
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, GovernanceOpId, RelationshipEventId},
    limits::{
        FROZEN_RELATIONSHIP_LANE_PROOF_BYTES, RELATIONSHIP_FREEZE_OPENING_BYTES,
        RELATIONSHIP_FREEZE_OPENINGS, RELATIONSHIP_LANE_MAP_HEADS, SPARSE_MERKLE_OPENING_BYTES,
        SPARSE_MERKLE_SIBLINGS,
    },
    relationship::{RelationshipLaneEventsV1, RelationshipLaneProofV1, SignedRelationshipEventV1},
    wire::{SparseMerkleRootV1, SparseMerkleSiblingKindV1, WireVersionV1},
};

macro_rules! fixed_hash {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name([u8; 32]);

        impl $name {
            pub const BYTE_LEN: usize = 32;

            #[must_use]
            pub const fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }

            #[must_use]
            pub const fn into_bytes(self) -> [u8; 32] {
                self.0
            }

            #[must_use]
            pub fn is_zero(self) -> bool {
                self.0 == [0; 32]
            }
        }
    };
}

fixed_hash!(
    /// Domain-separated sparse-map key for one peer lane selector.
    RelationshipLaneMapKeyV1
);
fixed_hash!(
    /// Domain-separated sparse-map value for one exact lane head.
    RelationshipLaneMapValueV1
);
fixed_hash!(
    /// Canonical normalized sparse-Merkle sibling hash.
    SparseMerkleHashV1
);
fixed_hash!(
    /// Exact crate H256 bitmap bytes, least-significant bit first per byte.
    SparseMerkleBitmapV1
);

pub type SparseMerkleSiblingsV1 = BoundedVec<SparseMerkleSiblingV1, SPARSE_MERKLE_SIBLINGS>;
pub type RelationshipLaneFreezeOpeningsV1 =
    BoundedVec<RelationshipLaneFreezeOpeningV1, RELATIONSHIP_FREEZE_OPENINGS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparseMerkleSiblingV1 {
    pub version: WireVersionV1,
    pub sibling_kind: SparseMerkleSiblingKindV1,
    pub node: SparseMerkleHashV1,
    pub zero_bits: SparseMerkleHashV1,
    pub zero_count: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneMapKeyBodyV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub peer_account: AccountId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneHeadV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub peer_account: AccountId,
    pub lane_seq: u16,
    pub event_id: RelationshipEventId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparseMerkleOpeningProofV1 {
    pub version: WireVersionV1,
    pub leaf_bitmap: SparseMerkleBitmapV1,
    pub siblings: SparseMerkleSiblingsV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneFreezeOpeningV1 {
    pub version: WireVersionV1,
    pub revoke_governance_op_id: GovernanceOpId,
    pub map_key: RelationshipLaneMapKeyV1,
    pub lane_head: RelationshipLaneHeadV1,
    pub proof: SparseMerkleOpeningProofV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenRelationshipLaneProofV1 {
    pub version: WireVersionV1,
    pub target_event_id: RelationshipEventId,
    pub events: RelationshipLaneEventsV1,
    pub freeze_openings: RelationshipLaneFreezeOpeningsV1,
}

impl RelationshipLaneMapKeyBodyV1 {
    pub fn validate_shape(&self) -> Result<(), RelationshipSmtError> {
        validate_selector(self.account_id, self.peer_account, self.device_generation)
    }
}

impl RelationshipLaneHeadV1 {
    pub fn validate_shape(&self) -> Result<(), RelationshipSmtError> {
        validate_selector(self.account_id, self.peer_account, self.device_generation)?;
        if !(1..=64).contains(&self.lane_seq) {
            return Err(RelationshipSmtError::InvalidLaneSequence);
        }
        Ok(())
    }

    pub fn validate_event(
        &self,
        event: &SignedRelationshipEventV1,
    ) -> Result<(), RelationshipSmtError> {
        self.validate_shape()?;
        event
            .validate_integrity()
            .map_err(|_| RelationshipSmtError::EventMismatch)?;
        let body = &event.unsigned.id_body;
        if body.account_id != self.account_id
            || body.peer_account != self.peer_account
            || body.author_device_id != self.device_id
            || body.author_device_generation != self.device_generation
            || body.lane_seq != self.lane_seq
            || event.unsigned.event_id != self.event_id
        {
            return Err(RelationshipSmtError::EventMismatch);
        }
        Ok(())
    }

    #[must_use]
    pub fn key_body(&self) -> RelationshipLaneMapKeyBodyV1 {
        RelationshipLaneMapKeyBodyV1 {
            version: WireVersionV1::new(),
            account_id: self.account_id,
            device_id: self.device_id,
            device_generation: self.device_generation,
            peer_account: self.peer_account,
        }
    }
}

impl SparseMerkleOpeningProofV1 {
    pub fn validate_shape(&self) -> Result<(), RelationshipSmtError> {
        let population = self
            .leaf_bitmap
            .as_bytes()
            .iter()
            .map(|byte| byte.count_ones() as usize)
            .sum::<usize>();
        if population != self.siblings.len() {
            return Err(RelationshipSmtError::BitmapPathLengthMismatch);
        }
        let mut path_index = 0;
        for height in 0..=u8::MAX {
            if bitmap_bit(self.leaf_bitmap.as_bytes(), height) {
                self.siblings.as_slice()[path_index].validate_at_height(height)?;
                path_index += 1;
            }
        }
        Ok(())
    }
}

impl RelationshipLaneFreezeOpeningV1 {
    /// Validates canonical opening shape without accepting governance authority.
    pub fn validate_shape(&self) -> Result<(), RelationshipSmtError> {
        self.lane_head.validate_shape()?;
        if self.map_key != derive_relationship_lane_map_key(&self.lane_head.key_body())? {
            return Err(RelationshipSmtError::OpeningKeyMismatch);
        }
        self.proof.validate_shape()
    }

    /// Verifies membership against one supplied root only.
    ///
    /// The relationship reducer must separately bind the governance id to an
    /// accepted effective code-three revoke, its exact root, and the complete
    /// freeze set before this membership result may grant authority.
    pub fn verify_membership_for_root(
        &self,
        root: SparseMerkleRootV1,
    ) -> Result<bool, RelationshipSmtError> {
        self.validate_shape()?;
        verify_relationship_lane_opening(
            root,
            self.map_key,
            Some(derive_relationship_lane_map_value(&self.lane_head)?),
            &self.proof,
        )
    }
}

impl FrozenRelationshipLaneProofV1 {
    /// Validates carrier shape and predecessor containment only.
    ///
    /// Signature, manifest, governance, fork reduction, and complete effective
    /// freeze-set checks remain mandatory reducer authority gates.
    pub fn validate_shape(&self) -> Result<(), RelationshipSmtError> {
        RelationshipLaneProofV1 {
            version: WireVersionV1::new(),
            target_event_id: self.target_event_id,
            events: self.events.clone(),
        }
        .validate_shape()
        .map_err(|_| RelationshipSmtError::InvalidLaneEvidence)?;
        if self.freeze_openings.is_empty() {
            return Err(RelationshipSmtError::MissingFreezeOpening);
        }
        if !self
            .freeze_openings
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].revoke_governance_op_id < pair[1].revoke_governance_op_id)
        {
            return Err(RelationshipSmtError::FreezeOpeningsNotSortedUnique);
        }

        let target = self
            .events
            .as_slice()
            .iter()
            .find(|event| event.unsigned.event_id == self.target_event_id)
            .ok_or(RelationshipSmtError::InvalidLaneEvidence)?;
        let target_body = &target.unsigned.id_body;
        for opening in self.freeze_openings.as_slice() {
            opening.validate_shape()?;
            let head = &opening.lane_head;
            if head.account_id != target_body.account_id
                || head.peer_account != target_body.peer_account
                || head.device_id != target_body.author_device_id
                || head.device_generation != target_body.author_device_generation
            {
                return Err(RelationshipSmtError::OpeningSelectorMismatch);
            }
            let head_event = self
                .events
                .as_slice()
                .iter()
                .find(|event| event.unsigned.event_id == head.event_id)
                .ok_or(RelationshipSmtError::OpeningHeadMissing)?;
            head.validate_event(head_event)?;
            if !event_is_ancestor(self.target_event_id, head.event_id, self.events.as_slice()) {
                return Err(RelationshipSmtError::TargetOutsideFrozenPrefix);
            }
        }
        Ok(())
    }
}

impl SparseMerkleSiblingV1 {
    fn from_merge_value(value: MergeValue) -> Result<Self, RelationshipSmtError> {
        let sibling = match value {
            MergeValue::Value(node) => Self {
                version: WireVersionV1::new(),
                sibling_kind: SparseMerkleSiblingKindV1::VALUE,
                node: SparseMerkleHashV1::from_bytes(node.into()),
                zero_bits: SparseMerkleHashV1::from_bytes([0; 32]),
                zero_count: 0,
            },
            MergeValue::MergeWithZero {
                base_node,
                zero_bits,
                zero_count,
            } => Self {
                version: WireVersionV1::new(),
                sibling_kind: SparseMerkleSiblingKindV1::MERGE_WITH_ZERO,
                node: SparseMerkleHashV1::from_bytes(base_node.into()),
                zero_bits: SparseMerkleHashV1::from_bytes(zero_bits.into()),
                zero_count,
            },
        };
        if sibling.node.is_zero() {
            return Err(RelationshipSmtError::ZeroSibling);
        }
        Ok(sibling)
    }

    fn to_merge_value(&self) -> MergeValue {
        if self.sibling_kind == SparseMerkleSiblingKindV1::VALUE {
            MergeValue::Value(H256::from(self.node.into_bytes()))
        } else {
            MergeValue::MergeWithZero {
                base_node: H256::from(self.node.into_bytes()),
                zero_bits: H256::from(self.zero_bits.into_bytes()),
                zero_count: self.zero_count,
            }
        }
    }

    fn validate_at_height(&self, height: u8) -> Result<(), RelationshipSmtError> {
        if self.node.is_zero() {
            return Err(RelationshipSmtError::ZeroSibling);
        }
        if self.sibling_kind == SparseMerkleSiblingKindV1::VALUE {
            if !self.zero_bits.is_zero() || self.zero_count != 0 {
                return Err(RelationshipSmtError::InvalidSiblingShape);
            }
            return Ok(());
        }

        if self.zero_count == 0 || self.zero_count > height {
            return Err(RelationshipSmtError::InvalidSiblingShape);
        }
        let start = height - self.zero_count;
        for bit in 0..=u8::MAX {
            if bitmap_bit(self.zero_bits.as_bytes(), bit) && !(start..height).contains(&bit) {
                return Err(RelationshipSmtError::InvalidSiblingShape);
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct HubRelationshipSmtHasherV1(blake3::Hasher);

impl Default for HubRelationshipSmtHasherV1 {
    fn default() -> Self {
        Self(blake3::Hasher::new_derive_key(
            "hub.relationship-lane-smt-node.v1",
        ))
    }
}

impl Hasher for HubRelationshipSmtHasherV1 {
    fn write_h256(&mut self, value: &H256) {
        self.0.update(value.as_slice());
    }

    fn write_byte(&mut self, byte: u8) {
        self.0.update(&[byte]);
    }

    fn finish(self) -> H256 {
        (*self.0.finalize().as_bytes()).into()
    }
}

impl Value for RelationshipLaneMapValueV1 {
    fn to_h256(&self) -> H256 {
        self.0.into()
    }

    fn zero() -> Self {
        Self([0; 32])
    }
}

type InnerLaneMap = SparseMerkleTree<
    HubRelationshipSmtHasherV1,
    RelationshipLaneMapValueV1,
    DefaultStore<RelationshipLaneMapValueV1>,
>;

pub struct RelationshipLaneMapV1 {
    tree: InnerLaneMap,
}

impl RelationshipLaneMapV1 {
    pub fn from_heads(heads: &[RelationshipLaneHeadV1]) -> Result<Self, RelationshipSmtError> {
        if heads.len() > RELATIONSHIP_LANE_MAP_HEADS {
            return Err(RelationshipSmtError::TooManyHeads {
                actual: heads.len(),
                max: RELATIONSHIP_LANE_MAP_HEADS,
            });
        }
        let mut keys = BTreeSet::new();
        let mut leaves = Vec::with_capacity(heads.len());
        for head in heads {
            head.validate_shape()?;
            let key = derive_relationship_lane_map_key(&head.key_body())?;
            if !keys.insert(key) {
                return Err(RelationshipSmtError::DuplicateMapKey);
            }
            let value = derive_relationship_lane_map_value(head)?;
            leaves.push((H256::from(key.into_bytes()), value));
        }
        let mut tree = InnerLaneMap::default();
        tree.update_all(leaves)
            .map_err(|_| RelationshipSmtError::TreeOperation)?;
        Ok(Self { tree })
    }

    #[must_use]
    pub fn root(&self) -> SparseMerkleRootV1 {
        SparseMerkleRootV1::from_bytes((*self.tree.root()).into())
    }

    pub fn opening(
        &self,
        key: RelationshipLaneMapKeyV1,
    ) -> Result<SparseMerkleOpeningProofV1, RelationshipSmtError> {
        let raw = self
            .tree
            .merkle_proof(vec![H256::from(key.into_bytes())])
            .map_err(|_| RelationshipSmtError::TreeOperation)?;
        let (bitmaps, path) = raw.take();
        let [bitmap]: [H256; 1] = bitmaps
            .try_into()
            .map_err(|_| RelationshipSmtError::MalformedProof)?;
        let siblings = path
            .into_iter()
            .map(SparseMerkleSiblingV1::from_merge_value)
            .collect::<Result<Vec<_>, _>>()?;
        let proof = SparseMerkleOpeningProofV1 {
            version: WireVersionV1::new(),
            leaf_bitmap: SparseMerkleBitmapV1::from_bytes(bitmap.into()),
            siblings: SparseMerkleSiblingsV1::new(siblings)
                .map_err(|_| RelationshipSmtError::MalformedProof)?,
        };
        proof.validate_shape()?;
        Ok(proof)
    }
}

pub fn verify_relationship_lane_opening(
    root: SparseMerkleRootV1,
    key: RelationshipLaneMapKeyV1,
    value: Option<RelationshipLaneMapValueV1>,
    proof: &SparseMerkleOpeningProofV1,
) -> Result<bool, RelationshipSmtError> {
    proof.validate_shape()?;
    if value.is_some_and(RelationshipLaneMapValueV1::is_zero) {
        return Err(RelationshipSmtError::ZeroDerivedValue);
    }
    let bitmap = H256::from(proof.leaf_bitmap.into_bytes());
    let path = proof
        .siblings
        .as_slice()
        .iter()
        .map(SparseMerkleSiblingV1::to_merge_value)
        .collect::<Vec<_>>();
    let reconstructed = MerkleProof::new(vec![bitmap], path);

    let (roundtrip_bitmaps, roundtrip_path) = reconstructed.clone().take();
    if roundtrip_bitmaps != [bitmap]
        || roundtrip_path.len() != proof.siblings.len()
        || roundtrip_path
            .into_iter()
            .map(SparseMerkleSiblingV1::from_merge_value)
            .collect::<Result<Vec<_>, _>>()?
            != proof.siblings.as_slice()
    {
        return Err(RelationshipSmtError::NonCanonicalProof);
    }

    reconstructed
        .verify::<HubRelationshipSmtHasherV1>(
            &H256::from(root.into_bytes()),
            vec![(
                H256::from(key.into_bytes()),
                value
                    .unwrap_or_else(RelationshipLaneMapValueV1::zero)
                    .to_h256(),
            )],
        )
        .map_err(|_| RelationshipSmtError::MalformedProof)
}

pub fn derive_relationship_lane_map_key(
    body: &RelationshipLaneMapKeyBodyV1,
) -> Result<RelationshipLaneMapKeyV1, RelationshipSmtError> {
    body.validate_shape()?;
    let canonical = crate::codec::encode_canonical_body(body)
        .map_err(|_| RelationshipSmtError::CanonicalEncoding)?;
    let bytes = blake3::derive_key(
        IdentifierDomain::RelationshipLaneMapKey.as_str(),
        &canonical,
    );
    Ok(RelationshipLaneMapKeyV1::from_bytes(bytes))
}

pub fn derive_relationship_lane_map_value(
    head: &RelationshipLaneHeadV1,
) -> Result<RelationshipLaneMapValueV1, RelationshipSmtError> {
    head.validate_shape()?;
    let canonical = crate::codec::encode_canonical_body(head)
        .map_err(|_| RelationshipSmtError::CanonicalEncoding)?;
    let value = RelationshipLaneMapValueV1::from_bytes(blake3::derive_key(
        IdentifierDomain::RelationshipLaneMapValue.as_str(),
        &canonical,
    ));
    if value.is_zero() {
        return Err(RelationshipSmtError::ZeroDerivedValue);
    }
    Ok(value)
}

fn event_is_ancestor(
    target: RelationshipEventId,
    head: RelationshipEventId,
    events: &[SignedRelationshipEventV1],
) -> bool {
    let mut current = head;
    for _ in 0..=events.len() {
        if current == target {
            return true;
        }
        let Some(previous) = events
            .iter()
            .find(|event| event.unsigned.event_id == current)
            .and_then(|event| event.unsigned.id_body.previous_event_id)
        else {
            return false;
        };
        current = previous;
    }
    false
}

fn validate_selector(
    account_id: AccountId,
    peer_account: AccountId,
    device_generation: u32,
) -> Result<(), RelationshipSmtError> {
    if account_id == peer_account {
        return Err(RelationshipSmtError::OwnerEqualsPeer);
    }
    if device_generation == 0 {
        return Err(RelationshipSmtError::InvalidDeviceGeneration);
    }
    Ok(())
}

fn bitmap_bit(bitmap: &[u8; 32], height: u8) -> bool {
    bitmap[usize::from(height / 8)] & (1 << (height % 8)) != 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelationshipSmtError {
    #[error("relationship lane-map owner must differ from peer")]
    OwnerEqualsPeer,
    #[error("relationship lane-map device generation must be at least one")]
    InvalidDeviceGeneration,
    #[error("relationship lane sequence must be in 1..=64")]
    InvalidLaneSequence,
    #[error("relationship lane head does not match its event")]
    EventMismatch,
    #[error("relationship lane-map exceeds head limit: {actual} > {max}")]
    TooManyHeads { actual: usize, max: usize },
    #[error("relationship lane-map contains a duplicate key")]
    DuplicateMapKey,
    #[error("relationship lane-map derived an invalid zero value")]
    ZeroDerivedValue,
    #[error("sparse-Merkle bitmap population does not match sibling count")]
    BitmapPathLengthMismatch,
    #[error("sparse-Merkle opening contains an explicit zero sibling")]
    ZeroSibling,
    #[error("sparse-Merkle sibling kind fields are inconsistent")]
    InvalidSiblingShape,
    #[error("sparse-Merkle opening is not canonical")]
    NonCanonicalProof,
    #[error("sparse-Merkle proof is malformed")]
    MalformedProof,
    #[error("sparse-Merkle tree operation failed")]
    TreeOperation,
    #[error("relationship lane-map canonical encoding failed")]
    CanonicalEncoding,
    #[error("relationship freeze opening map key does not match its lane head")]
    OpeningKeyMismatch,
    #[error("frozen relationship proof has invalid lane evidence")]
    InvalidLaneEvidence,
    #[error("frozen relationship proof requires at least one opening")]
    MissingFreezeOpening,
    #[error("relationship freeze openings must be governance-id sorted and unique")]
    FreezeOpeningsNotSortedUnique,
    #[error("relationship freeze opening selector does not match target lane")]
    OpeningSelectorMismatch,
    #[error("relationship freeze opening head event is missing")]
    OpeningHeadMissing,
    #[error("relationship target event is outside a frozen head prefix")]
    TargetOutsideFrozenPrefix,
}

macro_rules! canonical_body {
    ($type:ty, $name:literal, $max:expr, $validator:expr) => {
        impl private::Sealed for $type {}
        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    RelationshipLaneMapKeyBodyV1,
    "relationship-lane-map-key-body-v1",
    256,
    RelationshipLaneMapKeyBodyV1::validate_shape
);
canonical_body!(
    RelationshipLaneHeadV1,
    "relationship-lane-head-v1",
    256,
    RelationshipLaneHeadV1::validate_shape
);
canonical_body!(
    SparseMerkleOpeningProofV1,
    "sparse-merkle-opening-proof-v1",
    SPARSE_MERKLE_OPENING_BYTES,
    SparseMerkleOpeningProofV1::validate_shape
);
canonical_body!(
    RelationshipLaneFreezeOpeningV1,
    "relationship-lane-freeze-opening-v1",
    RELATIONSHIP_FREEZE_OPENING_BYTES,
    RelationshipLaneFreezeOpeningV1::validate_shape
);
canonical_body!(
    FrozenRelationshipLaneProofV1,
    "frozen-relationship-lane-proof-v1",
    FROZEN_RELATIONSHIP_LANE_PROOF_BYTES,
    FrozenRelationshipLaneProofV1::validate_shape
);
