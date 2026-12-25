//! Key bundles (P-KEY-BUNDLE section 2): one content-addressed blob per
//! rotation of a key line, from which each reader device fetches only its own
//! part.
//!
//! A bundle is a [`KeyBundleHeader`] -- the line, the epoch, the sealer, the
//! entry count and a table of chunks by device-id range, each with its hash --
//! and its [`KeyBundleChunk`]s, each sealing the epoch's key to at most
//! [`KEY_BUNDLE_CHUNK_DEVICES`] devices as compact grants
//! ([`crate::channel_epoch_key_grant::CompactKeyGrantGroup`]). The epoch's
//! announcement commits to the header's hash, length and chunk count
//! ([`crate::room_scoped_control::ChannelKeyBundleCommitment`]), so a device
//! that fetched the header and its own chunk from anyone checks both against
//! the signed announcement. Every entry is HPKE ciphertext to one device:
//! any member may serve any part.
//!
//! Shape validation establishes no authority: whether the sealer may
//! announce the epoch is the announcement's judgment, whether a target reads
//! the line the opener's.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    channel_epoch_key_grant::{CompactKeyGrantDevice, CompactKeyGrantGroup, KeyGrantor},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, ManifestId, RoomChannelId, RoomId, RoomOperationId,
    },
    limits::{
        KEY_BUNDLE_CHUNK_BYTES, KEY_BUNDLE_CHUNK_DEVICES, KEY_BUNDLE_HEADER_BYTES,
        KEY_GRANT_DEVICES_PER_ACCOUNT, MAX_KEY_BUNDLE_CHUNKS, SMALL_EXTENSION_BYTES,
    },
    room_scoped_control::ChannelKeyBundleCommitment,
    wire::WireVersion,
};

/// One chunk as the header lists it: the device-id range it covers, how many
/// devices it seals to, its encoded length and its hash
/// ([`derive_key_bundle_chunk_hash`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBundleChunkRef {
    pub first_device_id: DeviceId,
    pub last_device_id: DeviceId,
    pub devices: u16,
    pub bytes: u32,
    pub hash: [u8; 32],
}

/// A key bundle's header: what every reader fetches first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBundleHeader {
    pub version: WireVersion,
    pub room_id: RoomId,
    /// The key line: a channel's id, or the Space's line
    /// (`crate::room_scoped_control::derive_space_key_line_id`).
    pub line_id: RoomChannelId,
    pub epoch_id: ChannelKeyEpochId,
    pub sealer_account_id: AccountId,
    pub sealer_device_id: DeviceId,
    pub sealer_device_generation: u32,
    pub sealer_manifest_id: ManifestId,
    /// How many devices the whole bundle seals to.
    pub entry_count: u32,
    /// The chunks, ascending by device-id range, the ranges disjoint.
    pub chunks: BoundedVec<KeyBundleChunkRef, MAX_KEY_BUNDLE_CHUNKS>,
    pub ext: OpaqueExtensions,
}

impl KeyBundleHeader {
    pub fn validate_shape(&self) -> Result<(), KeyBundleShapeError> {
        let ids = [
            self.room_id.as_bytes(),
            self.line_id.as_bytes(),
            self.epoch_id.as_bytes(),
            self.sealer_account_id.as_bytes(),
            self.sealer_device_id.as_bytes(),
            self.sealer_manifest_id.as_bytes(),
        ];
        let chunks = self.chunks.as_slice();
        if ids.iter().any(|id| **id == [0; 32])
            || self.sealer_device_generation == 0
            || chunks.is_empty()
        {
            return Err(KeyBundleShapeError::InvalidHeader);
        }
        let mut entries = 0_u64;
        for chunk in chunks {
            if chunk.devices == 0
                || usize::from(chunk.devices) > KEY_BUNDLE_CHUNK_DEVICES
                || chunk.first_device_id > chunk.last_device_id
                || (chunk.devices == 1) != (chunk.first_device_id == chunk.last_device_id)
                || chunk.bytes == 0
                || chunk.hash == [0; 32]
            {
                return Err(KeyBundleShapeError::InvalidHeader);
            }
            entries += u64::from(chunk.devices);
        }
        let ascending = chunks
            .windows(2)
            .all(|pair| pair[0].last_device_id < pair[1].first_device_id);
        if !ascending || entries != u64::from(self.entry_count) {
            return Err(KeyBundleShapeError::InvalidHeader);
        }
        Ok(())
    }

    /// Who sealed every entry of the bundle.
    #[must_use]
    pub const fn grantor(&self) -> KeyGrantor {
        KeyGrantor {
            account_id: self.sealer_account_id,
            device_id: self.sealer_device_id,
            device_generation: self.sealer_device_generation,
            manifest_id: self.sealer_manifest_id,
        }
    }

    /// The index of the chunk whose range holds `device_id`, if any: the one
    /// a device fetches to read its own key.
    #[must_use]
    pub fn chunk_for(&self, device_id: DeviceId) -> Option<usize> {
        let chunks = self.chunks.as_slice();
        let index = chunks.partition_point(|chunk| chunk.last_device_id < device_id);
        chunks
            .get(index)
            .filter(|chunk| chunk.first_device_id <= device_id)
            .map(|_| index)
    }
}

/// One chunk: compact grants of one epoch to at most
/// [`KEY_BUNDLE_CHUNK_DEVICES`] devices, grouped by account, the groups
/// ascending by account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBundleChunk {
    pub version: WireVersion,
    pub epoch_id: ChannelKeyEpochId,
    pub groups: BoundedVec<CompactKeyGrantGroup, KEY_BUNDLE_CHUNK_DEVICES>,
    pub ext: OpaqueExtensions,
}

impl KeyBundleChunk {
    pub fn validate_shape(&self) -> Result<(), KeyBundleShapeError> {
        let groups = self.groups.as_slice();
        if self.epoch_id.as_bytes() == &[0; 32]
            || groups.is_empty()
            || self.device_count() > KEY_BUNDLE_CHUNK_DEVICES
            || !groups
                .windows(2)
                .all(|pair| pair[0].target_account_id < pair[1].target_account_id)
            || groups.iter().any(|group| group.validate_shape().is_err())
        {
            return Err(KeyBundleShapeError::InvalidChunk);
        }
        Ok(())
    }

    /// How many devices the chunk seals to.
    #[must_use]
    pub fn device_count(&self) -> usize {
        self.groups
            .as_slice()
            .iter()
            .map(|group| group.devices.len())
            .sum()
    }

    /// Whether this chunk, encoded as `bytes`, is the one `header` lists at
    /// `index`: the same epoch, length and hash, and every device within its
    /// range, as many as it says.
    #[must_use]
    pub fn matches(&self, header: &KeyBundleHeader, index: usize, bytes: &[u8]) -> bool {
        let Some(listed) = header.chunks.as_slice().get(index) else {
            return false;
        };
        let in_range = self.groups.as_slice().iter().all(|group| {
            group.devices.as_slice().iter().all(|device| {
                listed.first_device_id <= device.device_id
                    && device.device_id <= listed.last_device_id
            })
        });
        self.epoch_id == header.epoch_id
            && u32::try_from(bytes.len()).is_ok_and(|len| len == listed.bytes)
            && derive_key_bundle_chunk_hash(bytes) == listed.hash
            && self.device_count() == usize::from(listed.devices)
            && in_range
    }

    /// The group and grant of `device_id`, if the chunk seals to it.
    #[must_use]
    pub fn entry(
        &self,
        device_id: DeviceId,
    ) -> Option<(&CompactKeyGrantGroup, &CompactKeyGrantDevice)> {
        self.groups
            .as_slice()
            .iter()
            .find_map(|group| group.device(device_id).map(|device| (group, device)))
    }
}

/// The hash a key bundle is addressed by, which its announcement commits to:
/// BLAKE3 derive-key `hub.key-bundle.v1` over the header's canonical bytes.
#[must_use]
pub fn derive_key_bundle_hash(header_bytes: &[u8]) -> [u8; 32] {
    blake3::derive_key(IdentifierDomain::KeyBundle.as_str(), header_bytes)
}

/// One chunk's hash, as its header lists it: BLAKE3 derive-key
/// `hub.key-bundle-chunk.v1` over the chunk's canonical bytes.
#[must_use]
pub fn derive_key_bundle_chunk_hash(chunk_bytes: &[u8]) -> [u8; 32] {
    blake3::derive_key(IdentifierDomain::KeyBundleChunk.as_str(), chunk_bytes)
}

/// One device's sealed key before the bundle is chunked: its account's
/// fields and its grant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBundleEntry {
    pub target_account_id: AccountId,
    pub recipient_membership_operation_id: RoomOperationId,
    pub target_manifest_id: ManifestId,
    pub device: CompactKeyGrantDevice,
}

/// `entries`, ascending by device, cut into what one chunk each may hold.
fn chunked(entries: &[KeyBundleEntry]) -> Vec<&[KeyBundleEntry]> {
    let mut slices = Vec::new();
    let mut start = 0;
    let mut devices: BTreeMap<AccountId, usize> = BTreeMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let full = index - start == KEY_BUNDLE_CHUNK_DEVICES
            || devices.get(&entry.target_account_id) == Some(&KEY_GRANT_DEVICES_PER_ACCOUNT);
        if full {
            slices.push(&entries[start..index]);
            start = index;
            devices.clear();
        }
        *devices.entry(entry.target_account_id).or_default() += 1;
    }
    if start < entries.len() {
        slices.push(&entries[start..]);
    }
    slices
}

/// What a bundle is sealed for and by, beside its entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyBundleIdentity {
    pub room_id: RoomId,
    pub line_id: RoomChannelId,
    pub epoch_id: ChannelKeyEpochId,
    pub sealer: KeyGrantor,
}

/// A whole bundle with its encodings: what the sealer and the custodians
/// hold and serve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBundle {
    pub header: KeyBundleHeader,
    pub header_bytes: Vec<u8>,
    pub chunks: Vec<Vec<u8>>,
}

impl KeyBundle {
    /// Chunks `entries` by device id, at most [`KEY_BUNDLE_CHUNK_DEVICES`] a
    /// chunk, and assembles the header over them. A chunk names an account
    /// once, so it ends before one more device of an account than a group
    /// holds ([`KEY_GRANT_DEVICES_PER_ACCOUNT`]). Every device must appear
    /// once.
    pub fn assemble(
        identity: KeyBundleIdentity,
        mut entries: Vec<KeyBundleEntry>,
    ) -> Result<Self, KeyBundleError> {
        entries.sort_by_key(|entry| entry.device.device_id);
        if entries.is_empty()
            || entries
                .windows(2)
                .any(|pair| pair[0].device.device_id == pair[1].device.device_id)
        {
            return Err(KeyBundleError::Shape(KeyBundleShapeError::InvalidChunk));
        }
        let mut refs = Vec::new();
        let mut chunks = Vec::new();
        for slice in chunked(&entries) {
            let (Some(first), Some(last)) = (slice.first(), slice.last()) else {
                continue;
            };
            // Entries are ascending by device, so each account's devices are too.
            let mut accounts: BTreeMap<AccountId, (&KeyBundleEntry, Vec<CompactKeyGrantDevice>)> =
                BTreeMap::new();
            for entry in slice {
                accounts
                    .entry(entry.target_account_id)
                    .or_insert_with(|| (entry, Vec::new()))
                    .1
                    .push(entry.device.clone());
            }
            let invalid = || KeyBundleError::Shape(KeyBundleShapeError::InvalidChunk);
            let mut groups = Vec::with_capacity(accounts.len());
            for (account_id, (entry, devices)) in accounts {
                groups.push(CompactKeyGrantGroup {
                    target_account_id: account_id,
                    recipient_membership_operation_id: entry.recipient_membership_operation_id,
                    target_manifest_id: entry.target_manifest_id,
                    devices: BoundedVec::new(devices).map_err(|_| invalid())?,
                });
            }
            let chunk = KeyBundleChunk {
                version: WireVersion::new(),
                epoch_id: identity.epoch_id,
                groups: BoundedVec::new(groups).map_err(|_| invalid())?,
                ext: OpaqueExtensions::default(),
            };
            let bytes = encode_canonical_body(&chunk)?;
            refs.push(KeyBundleChunkRef {
                first_device_id: first.device.device_id,
                last_device_id: last.device.device_id,
                devices: u16::try_from(slice.len()).map_err(|_| KeyBundleError::TooLarge)?,
                bytes: u32::try_from(bytes.len()).map_err(|_| KeyBundleError::TooLarge)?,
                hash: derive_key_bundle_chunk_hash(&bytes),
            });
            chunks.push(bytes);
        }
        let header = KeyBundleHeader {
            version: WireVersion::new(),
            room_id: identity.room_id,
            line_id: identity.line_id,
            epoch_id: identity.epoch_id,
            sealer_account_id: identity.sealer.account_id,
            sealer_device_id: identity.sealer.device_id,
            sealer_device_generation: identity.sealer.device_generation,
            sealer_manifest_id: identity.sealer.manifest_id,
            entry_count: u32::try_from(entries.len()).map_err(|_| KeyBundleError::TooLarge)?,
            chunks: BoundedVec::new(refs).map_err(|_| KeyBundleError::TooLarge)?,
            ext: OpaqueExtensions::default(),
        };
        let header_bytes = encode_canonical_body(&header)?;
        Ok(Self {
            header,
            header_bytes,
            chunks,
        })
    }

    /// What the epoch's announcement commits to.
    pub fn commitment(&self) -> Result<ChannelKeyBundleCommitment, KeyBundleError> {
        let mut bytes = u64::try_from(self.header_bytes.len()).unwrap_or(u64::MAX);
        for chunk in &self.chunks {
            bytes = bytes.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
        }
        Ok(ChannelKeyBundleCommitment {
            hash: derive_key_bundle_hash(&self.header_bytes),
            bytes: u32::try_from(bytes).map_err(|_| KeyBundleError::TooLarge)?,
            chunks: u16::try_from(self.chunks.len()).map_err(|_| KeyBundleError::TooLarge)?,
        })
    }
}

/// Whether `header_bytes` is the header `commitment` names: its hash, and a
/// chunk count to match.
#[must_use]
pub fn header_matches(
    header: &KeyBundleHeader,
    header_bytes: &[u8],
    commitment: &ChannelKeyBundleCommitment,
) -> bool {
    derive_key_bundle_hash(header_bytes) == commitment.hash
        && header.chunks.len() == usize::from(commitment.chunks)
}

impl private::Sealed for KeyBundleHeader {}
impl CanonicalBody for KeyBundleHeader {
    const BODY_NAME: &'static str = "key-bundle-header-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = KEY_BUNDLE_HEADER_BYTES + SMALL_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        KeyBundleHeader::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("key bundle header is invalid"))
    }
}

impl private::Sealed for KeyBundleChunk {}
impl CanonicalBody for KeyBundleChunk {
    const BODY_NAME: &'static str = "key-bundle-chunk-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = KEY_BUNDLE_CHUNK_BYTES + SMALL_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        KeyBundleChunk::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("key bundle chunk is invalid"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyBundleShapeError {
    #[error(
        "key bundle header must name nonzero ids and list 1 to 1,024 disjoint ascending chunks \
         of 1 to 128 devices whose counts add up to its entry count"
    )]
    InvalidHeader,
    #[error(
        "key bundle chunk must name a nonzero epoch and hold 1 to 128 devices in valid groups \
         ascending by account"
    )]
    InvalidChunk,
}

#[derive(Debug, thiserror::Error)]
pub enum KeyBundleError {
    #[error(transparent)]
    Shape(#[from] KeyBundleShapeError),
    #[error(transparent)]
    Encode(#[from] CanonicalWireError),
    #[error("key bundle exceeds its bounds")]
    TooLarge,
}
