//! Neutral canonical sparse-Merkle opening wire primitives.

use serde::{Deserialize, Serialize};
use sparse_merkle_tree::{H256, merge::MergeValue};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, private},
    limits::{SPARSE_MERKLE_OPENING_BYTES, SPARSE_MERKLE_SIBLINGS},
    wire::{SparseMerkleSiblingKind, WireVersion},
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
    /// Canonical normalized sparse-Merkle sibling hash.
    SparseMerkleHash
);
fixed_hash!(
    /// Exact crate H256 bitmap bytes, least-significant bit first per byte.
    SparseMerkleBitmap
);

pub type SparseMerkleSiblings = BoundedVec<SparseMerkleSibling, SPARSE_MERKLE_SIBLINGS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparseMerkleSibling {
    pub version: WireVersion,
    pub sibling_kind: SparseMerkleSiblingKind,
    pub node: SparseMerkleHash,
    pub zero_bits: SparseMerkleHash,
    pub zero_count: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparseMerkleOpeningProof {
    pub version: WireVersion,
    pub leaf_bitmap: SparseMerkleBitmap,
    pub siblings: SparseMerkleSiblings,
}

impl SparseMerkleOpeningProof {
    pub fn validate_shape(&self) -> Result<(), SparseMerkleProofError> {
        let population = self
            .leaf_bitmap
            .as_bytes()
            .iter()
            .map(|byte| byte.count_ones() as usize)
            .sum::<usize>();
        if population != self.siblings.len() {
            return Err(SparseMerkleProofError::BitmapPathLengthMismatch);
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

impl SparseMerkleSibling {
    pub(crate) fn from_merge_value(value: MergeValue) -> Result<Self, SparseMerkleProofError> {
        let sibling = match value {
            MergeValue::Value(node) => Self {
                version: WireVersion::new(),
                sibling_kind: SparseMerkleSiblingKind::VALUE,
                node: SparseMerkleHash::from_bytes(node.into()),
                zero_bits: SparseMerkleHash::from_bytes([0; 32]),
                zero_count: 0,
            },
            MergeValue::MergeWithZero {
                base_node,
                zero_bits,
                zero_count,
            } => Self {
                version: WireVersion::new(),
                sibling_kind: SparseMerkleSiblingKind::MERGE_WITH_ZERO,
                node: SparseMerkleHash::from_bytes(base_node.into()),
                zero_bits: SparseMerkleHash::from_bytes(zero_bits.into()),
                zero_count,
            },
        };
        if sibling.node.is_zero() {
            return Err(SparseMerkleProofError::ZeroSibling);
        }
        Ok(sibling)
    }

    pub(crate) fn to_merge_value(&self) -> MergeValue {
        if self.sibling_kind == SparseMerkleSiblingKind::VALUE {
            MergeValue::Value(H256::from(self.node.into_bytes()))
        } else {
            MergeValue::MergeWithZero {
                base_node: H256::from(self.node.into_bytes()),
                zero_bits: H256::from(self.zero_bits.into_bytes()),
                zero_count: self.zero_count,
            }
        }
    }

    fn validate_at_height(&self, height: u8) -> Result<(), SparseMerkleProofError> {
        if self.node.is_zero() {
            return Err(SparseMerkleProofError::ZeroSibling);
        }
        if self.sibling_kind == SparseMerkleSiblingKind::VALUE {
            if !self.zero_bits.is_zero() || self.zero_count != 0 {
                return Err(SparseMerkleProofError::InvalidSiblingShape);
            }
            return Ok(());
        }
        if self.zero_count == 0 || self.zero_count > height {
            return Err(SparseMerkleProofError::InvalidSiblingShape);
        }
        let start = height - self.zero_count;
        for bit in 0..=u8::MAX {
            if bitmap_bit(self.zero_bits.as_bytes(), bit) && !(start..height).contains(&bit) {
                return Err(SparseMerkleProofError::InvalidSiblingShape);
            }
        }
        Ok(())
    }
}

fn bitmap_bit(bitmap: &[u8; 32], height: u8) -> bool {
    bitmap[usize::from(height / 8)] & (1 << (height % 8)) != 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SparseMerkleProofError {
    #[error("sparse-Merkle bitmap population does not match sibling count")]
    BitmapPathLengthMismatch,
    #[error("sparse-Merkle opening contains an explicit zero sibling")]
    ZeroSibling,
    #[error("sparse-Merkle sibling kind fields are inconsistent")]
    InvalidSiblingShape,
}

impl private::Sealed for SparseMerkleOpeningProof {}
impl CanonicalBody for SparseMerkleOpeningProof {
    const BODY_NAME: &'static str = "sparse-merkle-opening-proof-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = SPARSE_MERKLE_OPENING_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SparseMerkleOpeningProof::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid sparse-merkle-opening-proof-v1"))
    }
}
