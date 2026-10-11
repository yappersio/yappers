//! What a governance checkpoint commits to (P-SPACE-CHECKPOINTS section 2):
//! three sorted lists of entries -- the covered frontier, the current-state
//! rows and the stubs of what it lets a device prune -- each packed into
//! pages of at most [`CHECKPOINT_PAGE_BYTES`] and committed by a BLAKE3
//! Merkle root over the pages' hashes, so a joiner checks each page it
//! fetches alone, by its proof.
//!
//! An entry is the bytes a [`CheckpointEntry`] writer builds: a tag, then
//! fixed-width fields and length-prefixed bytes, so every device encodes the
//! same state to the same bytes. Entries are committed in ascending byte
//! order; a page holds whole entries, each behind its 4-byte length.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{AccountId, DeviceId, RoomId, RoomOperationId},
    limits::{CHECKPOINT_ATTESTATION_UNSIGNED_BYTES, SIGNED_CHECKPOINT_ATTESTATION_BYTES},
    wire::{Ed25519Signature, WireVersion},
};

/// The most bytes of entries one checkpoint page holds; an entry larger
/// than a page has a page of its own.
pub const CHECKPOINT_PAGE_BYTES: usize = 64 * 1024;

/// The most levels a page's proof climbs: 2^32 pages is far beyond any
/// Space.
pub const MAX_CHECKPOINT_PROOF_DEPTH: usize = 32;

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

    const fn page_context(self) -> &'static str {
        match self {
            Self::Covered => "iroh-hub governance checkpoint covered page v1",
            Self::State => "iroh-hub governance checkpoint state page v1",
            Self::Stubs => "iroh-hub governance checkpoint stubs page v1",
        }
    }
}

const NODE_CONTEXT: &str = "iroh-hub governance checkpoint merkle node v1";
const EMPTY_CONTEXT: &str = "iroh-hub governance checkpoint empty list v1";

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

/// The committed stub entry, independent of untrusted transport details.
/// v1: tag, operation id, chain ref, sequence, counted newest-loss ids.
/// v2 appends depth:u32 and ORIGINAL canonical body_bytes:u32, big-endian.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointStubCommitment {
    pub operation: RoomOperationId,
    pub chain: [u8; 32],
    pub seq: u64,
    pub newest_losses: Vec<RoomOperationId>,
    pub depth: Option<u32>,
    pub body_bytes: Option<u32>,
}

impl CheckpointStubCommitment {
    #[must_use]
    pub fn to_entry(&self, version: u8) -> Option<Vec<u8>> {
        let entry = CheckpointEntry::new(1)
            .id(self.operation.as_bytes())
            .id(&self.chain)
            .u64(self.seq)
            .ids(self.newest_losses.iter());
        match version {
            1 => Some(entry.into_bytes()),
            2 => Some(entry.u32(self.depth?).u32(self.body_bytes?).into_bytes()),
            _ => None,
        }
    }

    #[must_use]
    pub fn from_entry(bytes: &[u8], version: u8) -> Option<Self> {
        if bytes.first() != Some(&1) || !matches!(version, 1 | 2) {
            return None;
        }
        let operation = RoomOperationId::from_bytes(bytes.get(1..33)?.try_into().ok()?);
        let chain = bytes.get(33..65)?.try_into().ok()?;
        let seq = u64::from_be_bytes(bytes.get(65..73)?.try_into().ok()?);
        let count =
            usize::try_from(u32::from_be_bytes(bytes.get(73..77)?.try_into().ok()?)).ok()?;
        let end = 77_usize.checked_add(count.checked_mul(32)?)?;
        let newest_losses: Vec<_> = bytes
            .get(77..end)?
            .chunks_exact(32)
            .map(|id| id.try_into().ok().map(RoomOperationId::from_bytes))
            .collect::<Option<_>>()?;
        if seq == 0
            || operation.as_bytes() == &[0; 32]
            || chain == [0; 32]
            || newest_losses.iter().any(|id| id.as_bytes() == &[0; 32])
            || newest_losses.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return None;
        }
        let (depth, body_bytes) = match version {
            1 if bytes.len() == end => (None, None),
            2 if bytes.len() == end.checked_add(8)? => {
                let depth = u32::from_be_bytes(bytes.get(end..end + 4)?.try_into().ok()?);
                let measured = u32::from_be_bytes(bytes.get(end + 4..end + 8)?.try_into().ok()?);
                if measured == 0
                    || u64::from(measured) > crate::limits::ROOM_OPERATION_BODY_BYTES as u64
                {
                    return None;
                }
                (Some(depth), Some(measured))
            }
            _ => return None,
        };
        Some(Self {
            operation,
            chain,
            seq,
            newest_losses,
            depth,
            body_bytes,
        })
    }
}

/// `entries`, sorted and deduplicated, packed into pages: each a run of
/// whole entries behind their 4-byte lengths, at most
/// [`CHECKPOINT_PAGE_BYTES`] unless one entry alone is larger.
#[must_use]
pub fn checkpoint_pages(mut entries: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    entries.sort();
    entries.dedup();
    let mut pages: Vec<Vec<u8>> = Vec::new();
    let mut page: Vec<u8> = Vec::new();
    for entry in entries {
        let framed = 4 + entry.len();
        if !page.is_empty() && page.len() + framed > CHECKPOINT_PAGE_BYTES {
            pages.push(std::mem::take(&mut page));
        }
        let length = u32::try_from(entry.len()).unwrap_or(u32::MAX);
        page.extend_from_slice(&length.to_be_bytes());
        page.extend_from_slice(&entry);
    }
    if !page.is_empty() {
        pages.push(page);
    }
    pages
}

/// The entries of one page, in order; `None` for a page that does not
/// split into whole entries.
#[must_use]
pub fn checkpoint_page_entries(page: &[u8]) -> Option<Vec<&[u8]>> {
    let mut entries = Vec::new();
    let mut rest = page;
    while !rest.is_empty() {
        let (length, tail) = rest.split_first_chunk::<4>()?;
        let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
        if tail.len() < length {
            return None;
        }
        let (entry, tail) = tail.split_at(length);
        entries.push(entry);
        rest = tail;
    }
    Some(entries)
}

/// One page's hash in `list`.
#[must_use]
pub fn checkpoint_page_hash(list: CheckpointList, page: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(list.page_context());
    hasher.update(page);
    *hasher.finalize().as_bytes()
}

fn node_hash(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(NODE_CONTEXT);
    hasher.update(left);
    hasher.update(right);
    *hasher.finalize().as_bytes()
}

fn empty_root(list: CheckpointList) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(EMPTY_CONTEXT);
    hasher.update(&[list.code()]);
    *hasher.finalize().as_bytes()
}

/// The next level of a Merkle tree: each pair hashed, an odd last node
/// carried up as it is.
fn level_up(level: &[[u8; 32]]) -> Vec<[u8; 32]> {
    level
        .chunks(2)
        .map(|pair| match pair {
            [left, right] => node_hash(left, right),
            [single] => *single,
            _ => unreachable!("chunks of two"),
        })
        .collect()
}

/// The root committing `pages` of `list`: the Merkle root over their hashes,
/// a fixed value for no page.
#[must_use]
pub fn checkpoint_root(list: CheckpointList, pages: &[Vec<u8>]) -> [u8; 32] {
    let mut level: Vec<[u8; 32]> = pages
        .iter()
        .map(|page| checkpoint_page_hash(list, page))
        .collect();
    if level.is_empty() {
        return empty_root(list);
    }
    while level.len() > 1 {
        level = level_up(&level);
    }
    level[0]
}

/// The proof of page `index` of `pages`: the sibling hash at each level a
/// sibling exists, from the leaves up. `None` past the last page.
#[must_use]
pub fn checkpoint_page_proof(
    list: CheckpointList,
    pages: &[Vec<u8>],
    index: usize,
) -> Option<Vec<[u8; 32]>> {
    if index >= pages.len() {
        return None;
    }
    let mut level: Vec<[u8; 32]> = pages
        .iter()
        .map(|page| checkpoint_page_hash(list, page))
        .collect();
    let mut position = index;
    let mut proof = Vec::new();
    while level.len() > 1 {
        let sibling = position ^ 1;
        if let Some(hash) = level.get(sibling) {
            proof.push(*hash);
        }
        level = level_up(&level);
        position /= 2;
    }
    Some(proof)
}

/// Whether `page`, page `index` of `page_count`, belongs to the list `root`
/// commits, by its `proof`.
#[must_use]
pub fn verify_checkpoint_page(
    list: CheckpointList,
    root: &[u8; 32],
    index: usize,
    page_count: usize,
    page: &[u8],
    proof: &[[u8; 32]],
) -> bool {
    if index >= page_count || proof.len() > MAX_CHECKPOINT_PROOF_DEPTH {
        return false;
    }
    let mut hash = checkpoint_page_hash(list, page);
    let mut position = index;
    let mut width = page_count;
    let mut siblings = proof.iter();
    while width > 1 {
        let sibling = position ^ 1;
        if sibling < width {
            let Some(other) = siblings.next() else {
                return false;
            };
            hash = if position.is_multiple_of(2) {
                node_hash(&hash, other)
            } else {
                node_hash(other, &hash)
            };
        }
        position /= 2;
        width = width.div_ceil(2);
    }
    siblings.next().is_none() && hash == *root
}

/// What a device that recomputed a checkpoint itself signs
/// (P-SPACE-CHECKPOINTS section 6): the checkpoint and the state root it
/// found, as its account's device. A note, not a governance record: nothing
/// is stored for every member, and a joiner trusts a checkpoint once two
/// accounts besides its author attested it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointAttestationUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub checkpoint_operation_id: RoomOperationId,
    pub state_root: [u8; 32],
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

/// An attestation with its device's Ed25519 signature under
/// `SignatureDomain::CheckpointAttestation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
        if self.version.code() != WireVersion::new().code() {
            return Err(CheckpointAttestationShapeError::VersionMismatch);
        }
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
        if self.version.code() != WireVersion::new().code() {
            return Err(CheckpointAttestationShapeError::VersionMismatch);
        }
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(CheckpointAttestationShapeError::ZeroSignature);
        }
        Ok(())
    }
}

impl private::Sealed for CheckpointAttestationUnsigned {}
impl CanonicalBody for CheckpointAttestationUnsigned {
    const BODY_NAME: &'static str = "checkpoint-attestation-unsigned-v1";
    const MAX_BODY_BYTES: usize = CHECKPOINT_ATTESTATION_UNSIGNED_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        CheckpointAttestationUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid checkpoint attestation"))
    }
}

impl private::Sealed for SignedCheckpointAttestation {}
impl CanonicalBody for SignedCheckpointAttestation {
    const BODY_NAME: &'static str = "signed-checkpoint-attestation-v1";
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

    #[test]
    fn stub_v2_golden_binds_depth_and_original_bytes_and_legacy_stays_v1() {
        let committed = CheckpointStubCommitment {
            operation: RoomOperationId::from_bytes([0x11; 32]),
            chain: [0x22; 32],
            seq: 9,
            newest_losses: vec![RoomOperationId::from_bytes([0x33; 32])],
            depth: Some(7),
            body_bytes: Some(4096),
        };
        let v2 = committed.to_entry(2).unwrap();
        assert_eq!(
            v2,
            hex(include_str!(
                "../../../testdata/wire-v1/governance-checkpoint-stub-v2-entry.hex"
            ))
        );
        assert_eq!(
            CheckpointStubCommitment::from_entry(&v2, 2),
            Some(committed.clone())
        );
        assert!(CheckpointStubCommitment::from_entry(&v2, 1).is_none());
        let legacy = committed.to_entry(1).unwrap();
        let decoded = CheckpointStubCommitment::from_entry(&legacy, 1).unwrap();
        assert_eq!((decoded.depth, decoded.body_bytes), (None, None));
        assert!(CheckpointStubCommitment::from_entry(&legacy, 2).is_none());
        let pages = checkpoint_pages(vec![v2.clone()]);
        let root = checkpoint_root(CheckpointList::Stubs, &pages);
        let proof = checkpoint_page_proof(CheckpointList::Stubs, &pages, 0).unwrap();
        for at in [v2.len() - 8, v2.len() - 1] {
            let mut altered = v2.clone();
            altered[at] ^= 1;
            let altered_pages = checkpoint_pages(vec![altered]);
            assert!(!verify_checkpoint_page(
                CheckpointList::Stubs,
                &root,
                0,
                1,
                &altered_pages[0],
                &proof
            ));
        }
        let ext = crate::room_scoped_control::RoomGovernanceCheckpointExtensions {
            stub_entry_version: Some(2),
            ..Default::default()
        };
        let encoded = postcard::to_allocvec(&ext).unwrap();
        assert_eq!(
            encoded,
            hex(include_str!(
                "../../../testdata/wire-v1/governance-checkpoint-stub-v2-region.hex"
            ))
        );
        let older: crate::codec::OpaqueExtensions = postcard::from_bytes(&encoded).unwrap();
        assert_eq!(postcard::to_allocvec(&older).unwrap(), encoded);
    }

    fn entries(count: usize, size: usize) -> Vec<Vec<u8>> {
        (0..count)
            .map(|index| {
                let mut entry = CheckpointEntry::new(7)
                    .u32(u32::try_from(index).unwrap())
                    .into_bytes();
                entry.resize(size, 0xab);
                entry
            })
            .collect()
    }

    #[test]
    fn pages_hold_whole_entries_in_order_and_split_at_the_page_size() {
        let mut list = entries(40, 4_000);
        list.reverse();
        let pages = checkpoint_pages(list);
        assert!(pages.len() > 1);
        assert!(pages.iter().all(|page| page.len() <= CHECKPOINT_PAGE_BYTES));
        let read: Vec<Vec<u8>> = pages
            .iter()
            .flat_map(|page| checkpoint_page_entries(page).unwrap())
            .map(<[u8]>::to_vec)
            .collect();
        assert_eq!(read, entries(40, 4_000));
        assert!(checkpoint_page_entries(&[0, 0, 0, 9, 1]).is_none());
    }

    #[test]
    fn every_page_verifies_by_its_proof_and_no_other_does() {
        for count in [1, 2, 3, 5, 8, 13] {
            let pages: Vec<Vec<u8>> = (0..count).map(|index| vec![index; 3]).collect();
            let root = checkpoint_root(CheckpointList::State, &pages);
            for (index, page) in pages.iter().enumerate() {
                let proof = checkpoint_page_proof(CheckpointList::State, &pages, index).unwrap();
                assert!(verify_checkpoint_page(
                    CheckpointList::State,
                    &root,
                    index,
                    pages.len(),
                    page,
                    &proof
                ));
                assert!(!verify_checkpoint_page(
                    CheckpointList::Stubs,
                    &root,
                    index,
                    pages.len(),
                    page,
                    &proof
                ));
                assert!(!verify_checkpoint_page(
                    CheckpointList::State,
                    &root,
                    index,
                    pages.len(),
                    &[0xff],
                    &proof
                ));
            }
            assert!(checkpoint_page_proof(CheckpointList::State, &pages, pages.len()).is_none());
        }
        assert_ne!(
            checkpoint_root(CheckpointList::State, &[]),
            checkpoint_root(CheckpointList::Covered, &[])
        );
    }
}
