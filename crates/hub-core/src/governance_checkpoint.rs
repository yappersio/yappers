//! What a governance checkpoint commits to (P-SPACE-CHECKPOINTS section 2):
//! three lists of entries -- the covered frontier, the current-state rows and
//! the stubs of what it lets a device prune -- each committed by a binary
//! Merkle trie over the hashes of its distinct entries. The root depends only
//! on the set of entries, so insertion order and neighbours never enter it,
//! and one entry proves against the root by the path from its leaf up.
//!
//! An entry is the bytes a [`CheckpointEntry`] writer builds: a tag, then
//! fixed-width fields and length-prefixed bytes, so every device encodes the
//! same state to the same bytes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{AccountId, DeviceId, RoomId, RoomOperationId},
    limits::{CHECKPOINT_ATTESTATION_UNSIGNED_BYTES, SIGNED_CHECKPOINT_ATTESTATION_BYTES},
    wire::{Ed25519Signature, WireVersion},
};

/// The three lists a checkpoint commits, each under its own domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CheckpointList {
    /// Every chain of the covered scope, with its highest covered sequence.
    Covered,
    /// The current-state rows at the checkpoint's causal frontier.
    State,
    /// The stubs of the covered records a device may prune.
    Stubs,
}

impl CheckpointList {
    /// The list's wire code.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Covered => 1,
            Self::State => 2,
            Self::Stubs => 3,
        }
    }

    /// The list `code` names, when this build knows it.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Covered),
            2 => Some(Self::State),
            3 => Some(Self::Stubs),
            _ => None,
        }
    }

    const fn leaf_context(self) -> &'static str {
        match self {
            Self::Covered => "iroh-hub governance checkpoint covered leaf v1",
            Self::State => "iroh-hub governance checkpoint state leaf v1",
            Self::Stubs => "iroh-hub governance checkpoint stubs leaf v1",
        }
    }
}

const NODE_CONTEXT: &str = "iroh-hub governance checkpoint set node v1";
const EMPTY_CONTEXT: &str = "iroh-hub governance checkpoint empty set v1";

/// The most steps a proof carries: one per bit of a leaf.
pub const CHECKPOINT_PROOF_STEPS: usize = 256;

/// The proof of one entry: at each inner node on the path from the leaf to
/// the root, its bit index and the other child's hash. There is no wire form
/// yet; a future frame decoder must cap the step count at
/// [`CHECKPOINT_PROOF_STEPS`] before allocating.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointProof {
    pub steps: Vec<(u8, [u8; 32])>,
}

/// The root of `entries` (any order, duplicates allowed) and their distinct
/// count.
#[must_use]
pub fn checkpoint_set_root<'a>(
    list: CheckpointList,
    entries: impl Iterator<Item = &'a [u8]>,
) -> (u32, [u8; 32]) {
    let mut leaves: Vec<[u8; 32]> = entries.map(|entry| checkpoint_leaf(list, entry)).collect();
    leaves.sort_unstable();
    leaves.dedup();
    let count = u32::try_from(leaves.len()).unwrap_or(u32::MAX);
    let root = if leaves.is_empty() {
        empty_root(list)
    } else {
        set_top(&leaves)
    };
    (count, root)
}

/// The root of a sorted, deduplicated, non-empty set of leaves: the branch at
/// the first bit where its leaves differ, split by that bit.
fn set_top(leaves: &[[u8; 32]]) -> [u8; 32] {
    if let [leaf] = leaves {
        return *leaf;
    }
    let depth = first_differing_bit(&leaves[0], &leaves[leaves.len() - 1]);
    let split = leaves.partition_point(|leaf| !leaf_bit(leaf, usize::from(depth)));
    set_node(
        depth,
        &set_top(&leaves[..split]),
        &set_top(&leaves[split..]),
    )
}

/// The same set kept one change at a time.
#[derive(Clone)]
pub struct CheckpointSet {
    list: CheckpointList,
    multiplicity: BTreeMap<[u8; 32], u32>,
    trie: Option<TrieNode>,
}

impl CheckpointSet {
    /// An empty set of `list`.
    #[must_use]
    pub fn new(list: CheckpointList) -> Self {
        Self {
            list,
            multiplicity: BTreeMap::new(),
            trie: None,
        }
    }

    /// Adds `entry`; a second copy of one entry raises its multiplicity.
    pub fn add(&mut self, entry: &[u8]) {
        let leaf = checkpoint_leaf(self.list, entry);
        match self.multiplicity.get_mut(&leaf) {
            Some(count) => *count = count.saturating_add(1),
            None => {
                self.multiplicity.insert(leaf, 1);
                self.trie = Some(match self.trie.take() {
                    Some(node) => node.insert(leaf),
                    None => TrieNode::Leaf { leaf },
                });
            }
        }
    }

    /// Removes one copy of `entry`; `false` when none was present.
    pub fn remove(&mut self, entry: &[u8]) -> bool {
        let leaf = checkpoint_leaf(self.list, entry);
        let Some(count) = self.multiplicity.get_mut(&leaf) else {
            return false;
        };
        if *count > 1 {
            *count -= 1;
            return true;
        }
        self.multiplicity.remove(&leaf);
        let root = self.trie.take().expect("a counted leaf is in the trie");
        self.trie = match root.remove(&leaf) {
            Removal::Absent => unreachable!("a counted leaf is in the trie"),
            Removal::Empty => None,
            Removal::Replaced(node) => Some(node),
        };
        true
    }

    /// The number of distinct entries.
    #[must_use]
    pub fn len(&self) -> u32 {
        u32::try_from(self.multiplicity.len()).unwrap_or(u32::MAX)
    }

    /// Whether the set holds no entry.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The root of the set.
    #[must_use]
    pub fn root(&self) -> [u8; 32] {
        match &self.trie {
            Some(node) => node.hash(),
            None => empty_root(self.list),
        }
    }

    /// The proof of `entry`; `None` when the set does not hold it.
    #[must_use]
    pub fn prove(&self, entry: &[u8]) -> Option<CheckpointProof> {
        let leaf = checkpoint_leaf(self.list, entry);
        if !self.multiplicity.contains_key(&leaf) {
            return None;
        }
        let mut steps = Vec::new();
        if let Some(node) = &self.trie {
            node.prove(&leaf, &mut steps);
        }
        Some(CheckpointProof { steps })
    }
}

/// Whether `entry` is one of the entries `root` commits for `list`, by its
/// `proof`.
#[must_use]
pub fn verify_checkpoint_entry(
    list: CheckpointList,
    root: &[u8; 32],
    entry: &[u8],
    proof: &CheckpointProof,
) -> bool {
    if proof.steps.len() > CHECKPOINT_PROOF_STEPS {
        return false;
    }
    let leaf = checkpoint_leaf(list, entry);
    let mut hash = leaf;
    let mut below = CHECKPOINT_PROOF_STEPS;
    for &(depth, sibling) in &proof.steps {
        if usize::from(depth) >= below {
            return false;
        }
        hash = if leaf_bit(&leaf, usize::from(depth)) {
            set_node(depth, &sibling, &hash)
        } else {
            set_node(depth, &hash, &sibling)
        };
        below = usize::from(depth);
    }
    hash == *root
}

/// A path-compressed binary trie: a leaf, or the branch at the first bit
/// where its subtree's leaves differ, with the hash of both children.
#[derive(Clone)]
enum TrieNode {
    Leaf {
        leaf: [u8; 32],
    },
    Branch {
        depth: u8,
        zero: Box<TrieNode>,
        one: Box<TrieNode>,
        hash: [u8; 32],
    },
}

impl TrieNode {
    fn branch(depth: u8, zero: Self, one: Self) -> Self {
        let hash = set_node(depth, &zero.hash(), &one.hash());
        Self::Branch {
            depth,
            zero: Box::new(zero),
            one: Box::new(one),
            hash,
        }
    }

    fn hash(&self) -> [u8; 32] {
        match self {
            Self::Leaf { leaf } => *leaf,
            Self::Branch { hash, .. } => *hash,
        }
    }

    /// Adds `leaf` to this subtree, which must not hold it.
    fn insert(self, leaf: [u8; 32]) -> Self {
        match self {
            Self::Leaf { leaf: existing } => {
                if existing == leaf {
                    Self::Leaf { leaf: existing }
                } else {
                    Self::split(existing, leaf)
                }
            }
            Self::Branch {
                depth,
                zero,
                one,
                hash,
            } => {
                let existing = zero.first_leaf();
                let divergence = first_differing_bit(&existing, &leaf);
                if divergence < depth {
                    let subtree = Self::Branch {
                        depth,
                        zero,
                        one,
                        hash,
                    };
                    return if leaf_bit(&leaf, usize::from(divergence)) {
                        Self::branch(divergence, subtree, Self::Leaf { leaf })
                    } else {
                        Self::branch(divergence, Self::Leaf { leaf }, subtree)
                    };
                }
                if leaf_bit(&leaf, usize::from(depth)) {
                    Self::branch(depth, *zero, one.insert(leaf))
                } else {
                    Self::branch(depth, zero.insert(leaf), *one)
                }
            }
        }
    }

    /// A branch at the first bit where two distinct leaves differ, the leaf
    /// on bit 1 on the right.
    fn split(existing: [u8; 32], leaf: [u8; 32]) -> Self {
        let depth = first_differing_bit(&existing, &leaf);
        if leaf_bit(&leaf, usize::from(depth)) {
            Self::branch(depth, Self::Leaf { leaf: existing }, Self::Leaf { leaf })
        } else {
            Self::branch(depth, Self::Leaf { leaf }, Self::Leaf { leaf: existing })
        }
    }

    /// Any leaf of this subtree: its leaves share every bit above its branch
    /// depths, so its first difference from a new leaf is the subtree's.
    fn first_leaf(&self) -> [u8; 32] {
        match self {
            Self::Leaf { leaf } => *leaf,
            Self::Branch { zero, .. } => zero.first_leaf(),
        }
    }

    /// Removes `leaf` from this subtree.
    fn remove(self, leaf: &[u8; 32]) -> Removal {
        match self {
            Self::Leaf { leaf: existing } => {
                if existing == *leaf {
                    Removal::Empty
                } else {
                    Removal::Absent
                }
            }
            Self::Branch {
                depth, zero, one, ..
            } => {
                let high = leaf_bit(leaf, usize::from(depth));
                let (removed, kept) = if high {
                    (one.remove(leaf), zero)
                } else {
                    (zero.remove(leaf), one)
                };
                match removed {
                    Removal::Absent => Removal::Absent,
                    Removal::Empty => Removal::Replaced(*kept),
                    Removal::Replaced(node) => Removal::Replaced(if high {
                        Self::branch(depth, *kept, node)
                    } else {
                        Self::branch(depth, node, *kept)
                    }),
                }
            }
        }
    }

    /// Appends the proof steps of `leaf`, from the leaf up.
    fn prove(&self, leaf: &[u8; 32], steps: &mut Vec<(u8, [u8; 32])>) {
        if let Self::Branch {
            depth, zero, one, ..
        } = self
        {
            if leaf_bit(leaf, usize::from(*depth)) {
                one.prove(leaf, steps);
                steps.push((*depth, zero.hash()));
            } else {
                zero.prove(leaf, steps);
                steps.push((*depth, one.hash()));
            }
        }
    }
}

/// What removing a leaf from a subtree left behind.
enum Removal {
    /// The subtree does not hold the leaf.
    Absent,
    /// The subtree held only the leaf.
    Empty,
    /// The subtree now holds this.
    Replaced(TrieNode),
}

fn checkpoint_leaf(list: CheckpointList, entry: &[u8]) -> [u8; 32] {
    #[cfg(test)]
    count_hash();
    let mut hasher = blake3::Hasher::new_derive_key(list.leaf_context());
    hasher.update(entry);
    *hasher.finalize().as_bytes()
}

/// The hash of the branch at `depth` with `left` on bit 0 and `right` on bit
/// 1.
fn set_node(depth: u8, left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    #[cfg(test)]
    count_hash();
    let mut hasher = blake3::Hasher::new_derive_key(NODE_CONTEXT);
    hasher.update(&[depth]);
    hasher.update(left);
    hasher.update(right);
    *hasher.finalize().as_bytes()
}

fn empty_root(list: CheckpointList) -> [u8; 32] {
    #[cfg(test)]
    count_hash();
    let mut hasher = blake3::Hasher::new_derive_key(EMPTY_CONTEXT);
    hasher.update(&[list.code()]);
    *hasher.finalize().as_bytes()
}

/// The index of the first bit at which two distinct leaves differ.
fn first_differing_bit(left: &[u8; 32], right: &[u8; 32]) -> u8 {
    let byte = left
        .iter()
        .zip(right)
        .position(|(left, right)| left != right)
        .expect("distinct leaves");
    let bit = usize::try_from((left[byte] ^ right[byte]).leading_zeros()).expect("eight bits");
    u8::try_from(byte * 8 + bit).expect("a bit index below 256")
}

fn leaf_bit(leaf: &[u8; 32], bit: usize) -> bool {
    (leaf[bit / 8] >> (7 - bit % 8)) & 1 == 1
}

#[cfg(test)]
thread_local! {
    static HASH_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn reset_hash_count() {
    HASH_COUNT.with(|count| count.set(0));
}

#[cfg(test)]
fn hash_count() -> u64 {
    HASH_COUNT.with(std::cell::Cell::get)
}

#[cfg(test)]
fn count_hash() {
    HASH_COUNT.with(|count| count.set(count.get() + 1));
}

/// One entry of a checkpoint list, built field by field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckpointEntry(Vec<u8>);

impl CheckpointEntry {
    /// An entry of the kind `tag`.
    #[must_use]
    pub fn new(tag: u8) -> Self {
        Self(vec![tag])
    }

    #[must_use]
    pub fn id(mut self, id: &[u8; 32]) -> Self {
        self.0.extend_from_slice(id);
        self
    }

    #[must_use]
    pub fn u64(mut self, value: u64) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    #[must_use]
    pub fn u32(mut self, value: u32) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    #[must_use]
    pub fn flag(mut self, value: bool) -> Self {
        self.0.push(u8::from(value));
        self
    }

    /// One raw byte, for a flag set a later build may define more of.
    #[must_use]
    pub fn byte(mut self, value: u8) -> Self {
        self.0.push(value);
        self
    }

    /// Bytes behind their 4-byte length.
    #[must_use]
    pub fn bytes(mut self, value: &[u8]) -> Self {
        let length = u32::try_from(value.len()).unwrap_or(u32::MAX);
        self.0.extend_from_slice(&length.to_be_bytes());
        self.0.extend_from_slice(value);
        self
    }

    /// Every id of `ids`, behind their count.
    #[must_use]
    pub fn ids<'a>(self, ids: impl ExactSizeIterator<Item = &'a RoomOperationId>) -> Self {
        let count = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        ids.fold(self.u32(count), |entry, id| entry.id(id.as_bytes()))
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

crate::codec::extensions! {
    /// A checkpoint stub's optional fields: the smallest additive region a
    /// later build needs without a new entry kind (ROOM-D01).
    pub struct CheckpointStubExtensions {
        /// The epoch number of a stub standing for an effective
        /// `CHANNEL_KEY_EPOCH`; absent for every other stub. A manager's or
        /// reader's successor can then be judged after the announcement
        /// itself is pruned.
        2 => epoch: u32,
        /// The audience root id when the pruned record is a Space-line root
        /// carrier (ROOM-D01 final round): a successor root carrier names it
        /// as its previous root. Absent for a channel epoch and for a
        /// non-audience epoch.
        4 => root_id: [u8; 32],
        /// The pruned root carrier's own root epoch number, beside
        /// [`Self::root_id`].
        6 => root_epoch: u32,
        /// GOV-05: present (true) when the stub stands for an effective record of a device's
        /// own Space chain that saw a record of another account its own previous record had
        /// not: such a record opens a channel-creation bucket. Absent for every other stub.
        8 => opens_creation_bucket: bool,
    }
}

/// The committed stub entry, independent of untrusted transport details:
/// tag, operation id, chain ref, sequence, whether the stub carries a
/// previous operation and that id, counted newest-loss ids, the counted
/// causal frontier (`chain ref` then maximal operation id), depth:u32,
/// ORIGINAL canonical body_bytes:u32, the digest of the stub's per-subject
/// write clocks, big-endian, then the stub's optional region behind its
/// 4-byte length (ROOM-D01: an epoch number for an epoch stub). The previous
/// operation tells a fork below the stub apart: membership follows the stub's
/// branch, not its sequence alone. The frontier is the past's maxima on every
/// chain the record held, so a later record's frontier can be built from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointStubCommitment {
    pub operation: RoomOperationId,
    pub chain: [u8; 32],
    pub seq: u64,
    /// The record's previous operation on its chain, when it has one.
    pub previous: Option<RoomOperationId>,
    pub newest_losses: Vec<RoomOperationId>,
    /// Each chain of the record's causal past, its maximal operation there
    /// and that operation's sequence, ascending by chain.
    pub frontier: Vec<(crate::ids::ChainRef, u64, RoomOperationId)>,
    pub depth: u32,
    pub body_bytes: u32,
    /// BLAKE3 derive-key digest of the stub's write clocks, in canonical
    /// subject order (`hub_room::governance::stub::write_clocks_digest`).
    pub write_clocks: [u8; 32],
    /// The stub's optional region (ROOM-D01): the epoch number when the stub
    /// stands for an epoch announcement.
    pub ext: CheckpointStubExtensions,
}

impl CheckpointStubCommitment {
    #[must_use]
    pub fn to_entry(&self) -> Vec<u8> {
        let mut entry = CheckpointEntry::new(1)
            .id(self.operation.as_bytes())
            .id(&self.chain)
            .u64(self.seq)
            .flag(self.previous.is_some());
        if let Some(previous) = &self.previous {
            entry = entry.id(previous.as_bytes());
        }
        entry = entry.ids(self.newest_losses.iter());
        entry = entry.u32(u32::try_from(self.frontier.len()).unwrap_or(u32::MAX));
        for (chain, seq, id) in &self.frontier {
            entry = entry.id(chain.as_bytes()).u64(*seq).id(id.as_bytes());
        }
        // `CheckpointStubExtensions`'s serializer writes its region entries
        // directly: the only fallible step is encoding a known `u32`, which
        // cannot fail. A panic here would mean the type gained a fallible
        // known field; that must not silently drop the region.
        let ext = postcard::to_allocvec(&self.ext)
            .expect("a checkpoint stub's extension region always encodes");
        entry
            .u32(self.depth)
            .u32(self.body_bytes)
            .id(&self.write_clocks)
            .bytes(&ext)
            .into_bytes()
    }

    #[must_use]
    pub fn from_entry(bytes: &[u8]) -> Option<Self> {
        if bytes.first() != Some(&1) {
            return None;
        }
        let operation = RoomOperationId::from_bytes(bytes.get(1..33)?.try_into().ok()?);
        let chain = bytes.get(33..65)?.try_into().ok()?;
        let seq = u64::from_be_bytes(bytes.get(65..73)?.try_into().ok()?);
        let mut at = 73;
        let previous = match *bytes.get(at)? {
            0 => {
                at += 1;
                None
            }
            1 => {
                at += 1;
                let previous =
                    RoomOperationId::from_bytes(bytes.get(at..at + 32)?.try_into().ok()?);
                at += 32;
                Some(previous)
            }
            _ => return None,
        };
        let count =
            usize::try_from(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?)).ok()?;
        at += 4;
        let end = at.checked_add(count.checked_mul(32)?)?;
        let newest_losses: Vec<_> = bytes
            .get(at..end)?
            .chunks_exact(32)
            .map(|id| id.try_into().ok().map(RoomOperationId::from_bytes))
            .collect::<Option<_>>()?;
        at = end;
        let frontier_count =
            usize::try_from(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?)).ok()?;
        at += 4;
        let frontier_end = at.checked_add(frontier_count.checked_mul(72)?)?;
        let frontier: Vec<_> = bytes
            .get(at..frontier_end)?
            .chunks_exact(72)
            .map(|entry| {
                let chain: [u8; 32] = entry.get(..32)?.try_into().ok()?;
                let seq = u64::from_be_bytes(entry.get(32..40)?.try_into().ok()?);
                let id = RoomOperationId::from_bytes(entry.get(40..72)?.try_into().ok()?);
                Some((crate::ids::ChainRef::from_bytes(chain), seq, id))
            })
            .collect::<Option<_>>()?;
        if seq == 0
            || operation.as_bytes() == &[0; 32]
            || chain == [0; 32]
            || previous.is_some_and(|previous| previous.as_bytes() == &[0; 32])
            || newest_losses.iter().any(|id| id.as_bytes() == &[0; 32])
            || newest_losses.windows(2).any(|pair| pair[0] >= pair[1])
            || frontier.iter().any(|(chain, seq, id)| {
                chain.as_bytes() == &[0; 32] || *seq == 0 || id.as_bytes() == &[0; 32]
            })
            || frontier.windows(2).any(|pair| pair[0].0 >= pair[1].0)
        {
            return None;
        }
        let end = frontier_end;
        let depth = u32::from_be_bytes(bytes.get(end..end + 4)?.try_into().ok()?);
        let body_bytes = u32::from_be_bytes(bytes.get(end + 4..end + 8)?.try_into().ok()?);
        if body_bytes == 0
            || u64::from(body_bytes) > crate::limits::ROOM_OPERATION_BODY_BYTES as u64
        {
            return None;
        }
        let write_clocks = bytes.get(end + 8..end + 40)?.try_into().ok()?;
        let ext_at = end.checked_add(40)?;
        let ext_len = usize::try_from(u32::from_be_bytes(
            bytes.get(ext_at..ext_at + 4)?.try_into().ok()?,
        ))
        .ok()?;
        if ext_len > crate::limits::SMALL_EXTENSION_BYTES {
            return None;
        }
        let ext_end = ext_at.checked_add(4)?.checked_add(ext_len)?;
        if ext_end != bytes.len() {
            return None;
        }
        // Decode like every other extension region: no trailing bytes, then
        // the same caps every region gets, including the refusal of an
        // unknown critical (odd) field.
        let ext: CheckpointStubExtensions =
            crate::codec::decode_extension_value(bytes.get(ext_at + 4..ext_end)?).ok()?;
        crate::codec::validate_nested_region(
            &ext,
            crate::limits::SMALL_EXTENSION_BYTES,
            "checkpoint-stub-extensions-v1",
        )
        .ok()?;
        let value = Self {
            operation,
            chain,
            seq,
            previous,
            newest_losses,
            frontier,
            depth,
            body_bytes,
            write_clocks,
            ext,
        };
        // One signed and checkpointed stub has one canonical encoding. This
        // rejects overlong varints and any other byte form that decodes to
        // the same value.
        if value.to_entry() != bytes {
            return None;
        }
        Some(value)
    }
}

/// What a device that recomputed a checkpoint itself signs
/// (P-SPACE-CHECKPOINTS section 6): the checkpoint and the state root it
/// found, as its account's device. A note, not a governance record: nothing
/// is stored for every member, and a joiner trusts a checkpoint once two
/// accounts besides its author attested it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointAttestationUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub checkpoint_operation_id: RoomOperationId,
    pub state_root: [u8; 32],
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub ext: crate::codec::OpaqueExtensions,
}

/// An attestation with its device's Ed25519 signature under
/// `SignatureDomain::CheckpointAttestation`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedCheckpointAttestation {
    pub version: WireVersion,
    pub unsigned: CheckpointAttestationUnsigned,
    pub device_signature: Ed25519Signature,
}

/// Why an attestation's shape is invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CheckpointAttestationShapeError {
    #[error("checkpoint attestation version does not match the current wire version")]
    VersionMismatch,
    #[error("checkpoint attestation names a zero identifier")]
    ZeroIdentifier,
    #[error("checkpoint attestation device generation must be nonzero")]
    ZeroDeviceGeneration,
    #[error("checkpoint attestation device signature must not be zero")]
    ZeroSignature,
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl CheckpointAttestationUnsigned {
    pub fn validate_shape(&self) -> Result<(), CheckpointAttestationShapeError> {
        if all_zero(self.room_id.as_bytes())
            || all_zero(self.checkpoint_operation_id.as_bytes())
            || all_zero(self.account_id.as_bytes())
            || all_zero(self.device_id.as_bytes())
        {
            return Err(CheckpointAttestationShapeError::ZeroIdentifier);
        }
        if self.device_generation == 0 {
            return Err(CheckpointAttestationShapeError::ZeroDeviceGeneration);
        }
        Ok(())
    }
}

impl SignedCheckpointAttestation {
    pub fn validate_shape(&self) -> Result<(), CheckpointAttestationShapeError> {
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(CheckpointAttestationShapeError::ZeroSignature);
        }
        Ok(())
    }
}

impl private::Sealed for CheckpointAttestationUnsigned {}
impl CanonicalBody for CheckpointAttestationUnsigned {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "checkpoint-attestation-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = CHECKPOINT_ATTESTATION_UNSIGNED_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        CheckpointAttestationUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid checkpoint attestation"))
    }
}

impl private::Sealed for SignedCheckpointAttestation {}
impl CanonicalBody for SignedCheckpointAttestation {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.unsigned)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "signed-checkpoint-attestation-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = SIGNED_CHECKPOINT_ATTESTATION_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SignedCheckpointAttestation::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid signed checkpoint attestation"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &str) -> Vec<u8> {
        let bytes = bytes.trim();
        (0..bytes.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&bytes[at..at + 2], 16).unwrap())
            .collect()
    }

    fn sample_entry(index: u32) -> Vec<u8> {
        CheckpointEntry::new(7).u32(index).into_bytes()
    }

    fn sample_root(list: CheckpointList, entries: &[Vec<u8>]) -> (u32, [u8; 32]) {
        checkpoint_set_root(list, entries.iter().map(Vec::as_slice))
    }

    #[test]
    fn set_root_is_a_function_of_the_entry_set() {
        let entries: Vec<Vec<u8>> = (0..64).map(sample_entry).collect();
        let (count, root) = sample_root(CheckpointList::State, &entries);
        assert_eq!(count, 64);
        let mut reversed = entries.clone();
        reversed.reverse();
        assert_eq!(sample_root(CheckpointList::State, &reversed), (count, root));
        let mut duplicated = entries.clone();
        duplicated.extend(entries.iter().cloned());
        assert_eq!(
            sample_root(CheckpointList::State, &duplicated),
            (count, root)
        );
        assert_ne!(sample_root(CheckpointList::Covered, &entries).1, root);
        assert_ne!(sample_root(CheckpointList::Stubs, &entries).1, root);
    }

    #[test]
    fn incremental_set_matches_the_oracle_through_two_thousand_changes() {
        let mut seed = 0x5eed_2026_1117_u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            seed
        };
        let mut set = CheckpointSet::new(CheckpointList::State);
        let mut present: Vec<Vec<u8>> = Vec::new();
        for change in 0..2_000 {
            if !present.is_empty() && next() % 2 == 0 {
                let at = usize::try_from(next() % present.len() as u64).unwrap();
                let entry = present.swap_remove(at);
                assert!(set.remove(&entry), "change {change}: present entry removed");
            } else {
                let entry = CheckpointEntry::new(9).u64(next()).into_bytes();
                set.add(&entry);
                present.push(entry);
            }
            assert_eq!(
                (set.len(), set.root()),
                sample_root(CheckpointList::State, &present),
                "change {change}"
            );
        }
        assert!(!set.remove(&[0xff; 40]));
    }

    #[test]
    fn add_then_remove_restores_the_root() {
        let mut set = CheckpointSet::new(CheckpointList::State);
        let entries: Vec<Vec<u8>> = (0..32).map(sample_entry).collect();
        for entry in &entries {
            set.add(entry);
        }
        let before = (set.len(), set.root());
        let added = sample_entry(1_000);
        set.add(&added);
        assert_ne!((set.len(), set.root()), before);
        assert!(set.remove(&added));
        assert_eq!((set.len(), set.root()), before);
        assert!(!set.remove(&added));
    }

    #[test]
    fn duplicate_adds_count_once_and_remove_one_at_a_time() {
        let mut set = CheckpointSet::new(CheckpointList::Stubs);
        let entry = sample_entry(7);
        set.add(&entry);
        set.add(&entry);
        assert_eq!(set.len(), 1);
        assert!(!set.is_empty());
        let root = set.root();
        assert!(set.remove(&entry));
        assert_eq!((set.len(), set.root()), (1, root));
        assert!(set.prove(&entry).is_some());
        assert!(set.remove(&entry));
        assert!(set.is_empty());
        assert_eq!(set.root(), empty_root(CheckpointList::Stubs));
        assert!(set.prove(&entry).is_none());
        assert!(!set.remove(&entry));
    }

    #[test]
    fn every_entry_proves_and_no_other_entry_does() {
        let entries: Vec<Vec<u8>> = (0..16).map(sample_entry).collect();
        let mut set = CheckpointSet::new(CheckpointList::State);
        for entry in &entries {
            set.add(entry);
        }
        let root = set.root();
        for entry in &entries {
            let proof = set.prove(entry).expect("every committed entry proves");
            assert!(verify_checkpoint_entry(
                CheckpointList::State,
                &root,
                entry,
                &proof
            ));
            assert!(!verify_checkpoint_entry(
                CheckpointList::Covered,
                &root,
                entry,
                &proof
            ));
        }
        let outsider = sample_entry(1_000);
        assert!(set.prove(&outsider).is_none());
        let proof = set.prove(&entries[3]).unwrap();
        assert!(!verify_checkpoint_entry(
            CheckpointList::State,
            &root,
            &outsider,
            &proof
        ));
    }

    #[test]
    fn proof_checks_reject_bad_shapes() {
        let entries: Vec<Vec<u8>> = (0..16).map(sample_entry).collect();
        let mut set = CheckpointSet::new(CheckpointList::State);
        for entry in &entries {
            set.add(entry);
        }
        let root = set.root();
        let entry = &entries[3];
        let proof = set.prove(entry).unwrap();
        assert!(proof.steps.len() >= 2);

        let mut swapped = proof.clone();
        swapped.steps.swap(0, 1);
        assert!(!verify_checkpoint_entry(
            CheckpointList::State,
            &root,
            entry,
            &swapped
        ));
    }

    #[test]
    fn proof_depths_must_strictly_decrease() {
        let entries: Vec<Vec<u8>> = (0..16).map(sample_entry).collect();
        let mut set = CheckpointSet::new(CheckpointList::State);
        for entry in &entries {
            set.add(entry);
        }
        let root = set.root();
        let entry = &entries[3];
        let proof = set.prove(entry).unwrap();
        assert!(proof.steps.len() >= 2);

        // The second step repeats the first step's depth. The verifier refuses
        // at that depth check before it hashes the step, so the sibling bytes
        // cannot be the reason.
        let mut tied = proof.clone();
        tied.steps[1].0 = tied.steps[0].0;
        assert!(!verify_checkpoint_entry(
            CheckpointList::State,
            &root,
            entry,
            &tied
        ));

        // A strictly decreasing proof of the same length is not refused for
        // its shape: it hashes and fails only because a sibling is wrong.
        let mut wrong_sibling = proof.clone();
        wrong_sibling.steps[1].1 = [0; 32];
        assert!(!verify_checkpoint_entry(
            CheckpointList::State,
            &root,
            entry,
            &wrong_sibling
        ));
    }

    #[test]
    fn proof_length_is_capped_above_the_256_leaf_bits() {
        // 256 steps are the most a strictly decreasing u8 depth sequence can
        // hold; the 257th cannot be below the 256th and must be refused by the
        // length check before any step is hashed.
        let mut steps: Vec<(u8, [u8; 32])> =
            (0..=255_u8).rev().map(|depth| (depth, [0; 32])).collect();
        assert_eq!(steps.len(), CHECKPOINT_PROOF_STEPS);
        steps.push((0, [0; 32]));
        let too_long = CheckpointProof { steps };
        assert_eq!(too_long.steps.len(), CHECKPOINT_PROOF_STEPS + 1);
        assert!(!verify_checkpoint_entry(
            CheckpointList::State,
            &[0; 32],
            &sample_entry(1),
            &too_long
        ));
    }

    #[test]
    fn one_add_into_four_thousand_entries_hashes_at_most_sixty_four_nodes() {
        let mut set = CheckpointSet::new(CheckpointList::State);
        let mut seed = 0x4096_u64;
        for _ in 0..4_096 {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            set.add(&CheckpointEntry::new(9).u64(seed).into_bytes());
        }
        reset_hash_count();
        set.add(&sample_entry(4_096));
        assert!(hash_count() <= 64, "one add hashed {} nodes", hash_count());
    }

    fn hex_bytes(bytes: &[u8]) -> Vec<u8> {
        bytes
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    fn golden(name: &str) -> Vec<u8> {
        include_str!("../../../testdata/wire-v1/governance-checkpoint-set-vectors.txt")
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key == name).then(|| hex_bytes(value.as_bytes()))
            })
            .unwrap_or_else(|| panic!("missing golden vector {name}"))
    }

    #[test]
    fn checkpoint_set_vectors_are_frozen() {
        for (name, bytes) in set_vectors() {
            assert_eq!(bytes, golden(name), "golden vector changed: {name}");
        }
    }

    #[test]
    #[ignore = "manual governance checkpoint set vector regeneration"]
    fn print_governance_checkpoint_set_vectors() {
        use std::fmt::Write as _;
        let mut output = String::from(
            "# Hub governance checkpoint set V1 vectors, generated by print_governance_checkpoint_set_vectors.\n\
             # entries-257-entry-0-proof is a TEST-ONLY layout: u16 count ++ (depth ++ sibling)*.\n\
             # CheckpointProof has no wire form yet; a future frame decoder must cap the\n\
             # step count at CHECKPOINT_PROOF_STEPS = 256 before allocating.\n",
        );
        for (name, bytes) in set_vectors() {
            write!(output, "{name}=").unwrap();
            for byte in bytes {
                write!(output, "{byte:02x}").unwrap();
            }
            output.push('\n');
        }
        if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
            std::fs::write(path, output).unwrap();
        } else {
            print!("{output}");
        }
    }

    fn set_vectors() -> Vec<(&'static str, Vec<u8>)> {
        let one = vec![sample_entry(1)];
        let (_, one_root) = sample_root(CheckpointList::State, &one);
        let (_, one_covered_root) = sample_root(CheckpointList::Covered, &one);
        let (_, one_stubs_root) = sample_root(CheckpointList::Stubs, &one);

        let mut bit_zero_clear = None;
        let mut bit_zero_set = None;
        for index in 0..10_000 {
            let candidate = sample_entry(index);
            if leaf_bit(&checkpoint_leaf(CheckpointList::State, &candidate), 0) {
                bit_zero_set.get_or_insert(candidate);
            } else {
                bit_zero_clear.get_or_insert(candidate);
            }
            if bit_zero_clear.is_some() && bit_zero_set.is_some() {
                break;
            }
        }
        let bit_zero_pair = vec![
            bit_zero_clear.expect("a leaf with bit 0 clear"),
            bit_zero_set.expect("a leaf with bit 0 set"),
        ];

        let mut by_prefix: BTreeMap<[u8; 2], Vec<u8>> = BTreeMap::new();
        let mut long_prefix_pair = None;
        for index in 0..10_000 {
            let candidate = sample_entry(index);
            let leaf = checkpoint_leaf(CheckpointList::State, &candidate);
            let prefix = [leaf[0], leaf[1]];
            if let Some(previous) = by_prefix.get(&prefix) {
                long_prefix_pair = Some(vec![previous.clone(), candidate]);
                break;
            }
            by_prefix.insert(prefix, candidate);
        }
        let long_prefix_pair = long_prefix_pair.expect("two leaves share a 16-bit prefix");
        let bit_zero_leaves: Vec<[u8; 32]> = bit_zero_pair
            .iter()
            .map(|entry| checkpoint_leaf(CheckpointList::State, entry))
            .collect();
        assert_ne!(
            leaf_bit(&bit_zero_leaves[0], 0),
            leaf_bit(&bit_zero_leaves[1], 0)
        );
        let long_prefix_leaves: Vec<[u8; 32]> = long_prefix_pair
            .iter()
            .map(|entry| checkpoint_leaf(CheckpointList::State, entry))
            .collect();
        assert!(first_differing_bit(&long_prefix_leaves[0], &long_prefix_leaves[1]) >= 16);

        let many: Vec<Vec<u8>> = (0..257).map(sample_entry).collect();
        let (_, many_root) = sample_root(CheckpointList::Stubs, &many);
        let mut many_set = CheckpointSet::new(CheckpointList::Stubs);
        for entry in &many {
            many_set.add(entry);
        }
        assert_eq!(many_set.root(), many_root);
        let proof = many_set
            .prove(&many[0])
            .expect("an entry of the set proves");
        assert!(verify_checkpoint_entry(
            CheckpointList::Stubs,
            &many_root,
            &many[0],
            &proof
        ));
        let mut proof_bytes = u16::try_from(proof.steps.len())
            .unwrap()
            .to_be_bytes()
            .to_vec();
        for (depth, sibling) in &proof.steps {
            proof_bytes.push(*depth);
            proof_bytes.extend_from_slice(sibling);
        }

        vec![
            (
                "empty-covered-root",
                empty_root(CheckpointList::Covered).to_vec(),
            ),
            (
                "empty-state-root",
                empty_root(CheckpointList::State).to_vec(),
            ),
            (
                "empty-stubs-root",
                empty_root(CheckpointList::Stubs).to_vec(),
            ),
            ("one-entry-root", one_root.to_vec()),
            ("one-entry-covered-root", one_covered_root.to_vec()),
            ("one-entry-stubs-root", one_stubs_root.to_vec()),
            (
                "two-bit0-root",
                sample_root(CheckpointList::State, &bit_zero_pair)
                    .1
                    .to_vec(),
            ),
            (
                "two-long-prefix-root",
                sample_root(CheckpointList::State, &long_prefix_pair)
                    .1
                    .to_vec(),
            ),
            ("entries-257-root", many_root.to_vec()),
            ("entries-257-entry-0-proof", proof_bytes),
        ]
    }

    #[test]
    #[ignore = "manual governance checkpoint stub entry regeneration"]
    fn print_governance_checkpoint_stub_entry() {
        let committed = stub_commitment_sample();
        let entry = committed.to_entry();
        let mut output = String::new();
        for byte in &entry {
            use std::fmt::Write as _;
            write!(output, "{byte:02x}").unwrap();
        }
        if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
            std::fs::write(path, output).unwrap();
        } else {
            print!("{output}");
        }
    }

    fn stub_commitment_sample() -> CheckpointStubCommitment {
        CheckpointStubCommitment {
            operation: RoomOperationId::from_bytes([0x11; 32]),
            chain: [0x22; 32],
            seq: 9,
            previous: Some(RoomOperationId::from_bytes([0x55; 32])),
            newest_losses: vec![RoomOperationId::from_bytes([0x33; 32])],
            frontier: vec![(
                crate::ids::ChainRef::from_bytes([0x66; 32]),
                6,
                RoomOperationId::from_bytes([0x77; 32]),
            )],
            depth: 7,
            body_bytes: 4096,
            write_clocks: [0x44; 32],
            ext: CheckpointStubExtensions {
                epoch: Some(7),
                ..Default::default()
            },
        }
    }

    #[test]
    fn stub_golden_binds_depth_original_bytes_and_write_clocks() {
        let committed = stub_commitment_sample();
        let entry = committed.to_entry();
        assert_eq!(
            entry,
            hex(include_str!(
                "../../../testdata/wire-v1/governance-checkpoint-stub-entry.hex"
            ))
        );
        assert_eq!(
            CheckpointStubCommitment::from_entry(&entry),
            Some(committed.clone())
        );
        // An entry without its trailing optional region is not one.
        assert!(CheckpointStubCommitment::from_entry(&entry[..entry.len() - 8]).is_none());
        // Nor is one without the write-clock digest and the region before it.
        assert!(CheckpointStubCommitment::from_entry(&entry[..entry.len() - 40]).is_none());
        // Nor is one without the depth and byte count before those.
        assert!(CheckpointStubCommitment::from_entry(&entry[..entry.len() - 48]).is_none());
        let mut set = CheckpointSet::new(CheckpointList::Stubs);
        set.add(&entry);
        let root = set.root();
        assert_eq!(
            root,
            checkpoint_set_root(CheckpointList::Stubs, std::iter::once(entry.as_slice())).1
        );
        let proof = set.prove(&entry).unwrap();
        assert!(verify_checkpoint_entry(
            CheckpointList::Stubs,
            &root,
            &entry,
            &proof
        ));
        for at in [entry.len() - 8, entry.len() - 1] {
            let mut altered = entry.clone();
            altered[at] ^= 1;
            assert!(!verify_checkpoint_entry(
                CheckpointList::Stubs,
                &root,
                &altered,
                &proof
            ));
        }
    }

    /// The region's 4-byte length and its decoded bytes, at the entry's end.
    fn stub_ext(entry: &[u8]) -> (usize, usize) {
        let len = usize::try_from(u32::from_be_bytes(
            entry[entry.len() - 8..entry.len() - 4].try_into().unwrap(),
        ))
        .unwrap();
        (entry.len() - 4 - len, len)
    }

    #[test]
    fn stub_entry_refuses_trailing_junk_inside_the_optional_region() {
        let mut entry = stub_commitment_sample().to_entry();
        let (_, len) = stub_ext(&entry);
        let at = entry.len() - 8;
        entry[at..at + 4].copy_from_slice(&u32::try_from(len + 1).unwrap().to_be_bytes());
        entry.push(0);
        assert!(CheckpointStubCommitment::from_entry(&entry).is_none());
    }

    #[test]
    fn stub_entry_refuses_an_oversize_optional_region() {
        let mut sample = stub_commitment_sample();
        sample
            .ext
            .unknown
            .push(8, vec![0xaa; crate::limits::SMALL_EXTENSION_BYTES]);
        assert!(CheckpointStubCommitment::from_entry(&sample.to_entry()).is_none());
    }

    #[test]
    fn stub_entry_refuses_an_unknown_odd_field_and_keeps_an_even_one() {
        let mut odd = stub_commitment_sample();
        odd.ext.unknown.push(7, vec![1]);
        assert!(CheckpointStubCommitment::from_entry(&odd.to_entry()).is_none());

        // Field 8 is now a known bool. A malformed value must still fail.
        let mut malformed = stub_commitment_sample();
        malformed.ext.unknown.push(8, vec![2, 3]);
        assert!(CheckpointStubCommitment::from_entry(&malformed.to_entry()).is_none());

        let mut even = stub_commitment_sample();
        even.ext.unknown.push(10, vec![2, 3]);
        let entry = even.to_entry();
        assert_eq!(CheckpointStubCommitment::from_entry(&entry), Some(even));
    }

    #[test]
    fn stub_entry_refuses_a_noncanonical_region_encoding() {
        let entry = stub_commitment_sample().to_entry();
        let (ext_at, len) = stub_ext(&entry);
        assert_eq!(len, 4);
        // The region's own length prefix `03` in an overlong two-byte form.
        let mut altered = entry[..ext_at - 4].to_vec();
        altered.extend_from_slice(&5_u32.to_be_bytes());
        altered.extend([0x83, 0x00, 0x02, 0x01, 0x07]);
        assert!(CheckpointStubCommitment::from_entry(&altered).is_none());
    }
}
