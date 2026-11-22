//! The Spaces a device restored from the recovery words alone gets back (rank 35).
//!
//! An account's Space list lives in its account core's Space directory, which only a backup
//! or a sibling device carries. A device restored from the words alone learns it from two
//! independent sources, each a fallback for the other:
//!
//! - the account's own mailbox recovery record, whose metadata carries the directory in its
//!   extension region (`RecoveryMetadata.ext.spaces`), encrypted like the rest of the record;
//! - a friend answering the restored device's root-signed SPACES ask over the backup-buddy
//!   exchange, with the Spaces both accounts are members of. This one needs no project server.
//!
//! Each entry names one membership incarnation of the account and up to
//! [`SPACE_DIRECTORY_BOOTSTRAP_HINTS`] members to fetch it from. Hints only: the Space's own
//! signed operations stay the only membership authority, and everything fetched is verified.
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, private},
    ids::{AccountId, IrohEndpointId, RoomId, RoomOperationId},
    limits::{SMALL_EXTENSION_BYTES, SPACE_DIRECTORY_BOOTSTRAP_HINTS, SPACE_DIRECTORY_ROOMS},
    manifest::DirectRouteAddress,
    room_scoped_control::SpaceKind,
    wire::WireVersion,
};

/// The longest relay URL a hint carries, in bytes (a restore rendezvous hint's bound).
pub const SPACE_RECOVERY_RELAY_URL_BYTES: usize = 192;
/// The most direct addresses a hint carries. A device in privacy mode shares none.
pub const SPACE_RECOVERY_DIRECT_ADDRESSES: usize = 2;
/// Exact maximum canonical hint: 32-byte account + 32-byte endpoint + an optional relay URL
/// (one tag byte, a two-byte length and its bytes) + a one-byte count of direct addresses,
/// each one family byte, at most 16 address bytes and a three-byte port varint.
pub const SPACE_RECOVERY_HINT_BYTES: usize =
    32 + 32 + (1 + 2 + SPACE_RECOVERY_RELAY_URL_BYTES) + 1 + SPACE_RECOVERY_DIRECT_ADDRESSES * 20;
/// Exact maximum canonical entry: 32-byte room + 32-byte incarnation + a three-byte kind
/// varint + a ten-byte join time varint + a one-byte hint count and the hints.
pub const SPACE_RECOVERY_ENTRY_BYTES: usize =
    32 + 32 + 3 + 10 + 1 + SPACE_DIRECTORY_BOOTSTRAP_HINTS * SPACE_RECOVERY_HINT_BYTES;
/// Maximum canonical directory: the version byte, a three-byte entry count, every entry the
/// account's own Space directory can list, and the extension region.
pub const SPACE_RECOVERY_DIRECTORY_BYTES: usize =
    1 + 3 + SPACE_DIRECTORY_ROOMS * SPACE_RECOVERY_ENTRY_BYTES + SMALL_EXTENSION_BYTES;

/// One member device a restored device can fetch a Space from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceRecoveryHint {
    pub account_id: AccountId,
    pub endpoint_id: IrohEndpointId,
    /// The relay the device was last known at, if any.
    pub relay_url: Option<BoundedString<SPACE_RECOVERY_RELAY_URL_BYTES>>,
    /// Direct addresses it was last known at; empty from a device in privacy mode.
    pub direct_addresses: BoundedVec<DirectRouteAddress, SPACE_RECOVERY_DIRECT_ADDRESSES>,
}

/// One membership incarnation of the account and where to fetch its Space from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceRecoveryEntry {
    pub room_id: RoomId,
    /// The account's membership incarnation: the Space genesis for its owner, the accepting
    /// operation for anyone else.
    pub membership_operation_id: RoomOperationId,
    pub kind: SpaceKind,
    /// When the account joined, by its directory; 0 when the source does not know.
    pub joined_at_ms: u64,
    /// Members to fetch it from, one endpoint each, never the account itself. A friend's
    /// answer names the friend first.
    pub hints: BoundedVec<SpaceRecoveryHint, SPACE_DIRECTORY_BOOTSTRAP_HINTS>,
}

/// The Spaces one source hands a restored device, strictly ascending by room and incarnation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceRecoveryDirectory {
    pub version: WireVersion,
    pub entries: BoundedVec<SpaceRecoveryEntry, SPACE_DIRECTORY_ROOMS>,
    pub ext: OpaqueExtensions,
}

impl private::Sealed for SpaceRecoveryDirectory {}
impl CanonicalBody for SpaceRecoveryDirectory {
    const BODY_NAME: &'static str = "space-recovery-directory-v1";
    const MAX_BODY_BYTES: usize = SPACE_RECOVERY_DIRECTORY_BYTES;
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let entries = self.entries.as_slice();
        if entries.windows(2).any(|pair| match pair {
            [first, second] => {
                (first.room_id, first.membership_operation_id)
                    >= (second.room_id, second.membership_operation_id)
            }
            _ => false,
        }) {
            return Err(CanonicalShapeError::new(
                "space recovery entries are not strictly ascending",
            ));
        }
        for entry in entries {
            let hints = entry.hints.as_slice();
            if hints.iter().enumerate().any(|(index, hint)| {
                hints
                    .iter()
                    .skip(index + 1)
                    .any(|other| other.account_id == hint.account_id)
            }) {
                return Err(CanonicalShapeError::new(
                    "space recovery hints name an account twice",
                ));
            }
        }
        Ok(())
    }
}

impl SpaceRecoveryDirectory {
    /// The canonical directory of `entries`: sorted by room and incarnation, one entry each.
    #[must_use]
    pub fn from_entries(mut entries: Vec<SpaceRecoveryEntry>) -> Option<Self> {
        entries.sort_by_key(|entry| (entry.room_id, entry.membership_operation_id));
        entries.dedup_by_key(|entry| (entry.room_id, entry.membership_operation_id));
        Some(Self {
            version: WireVersion::new(),
            entries: BoundedVec::new(entries).ok()?,
            ext: OpaqueExtensions::default(),
        })
    }
}

/// The most chunk records one path-3 publication spans; with a chunk's plaintext about 600
/// bytes, a directory of about 19 KB: about 50 Spaces with their hints. A larger directory
/// keeps its most recently joined Spaces.
pub const SPACE_DHT_MAX_CHUNKS: u16 = 32;

/// Path 3's manifest: which chunk records, under a generation, carry one publication of the
/// account's directory, and the digest of their concatenation (a canonical
/// [`SpaceRecoveryDirectory`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceDhtManifest {
    pub version: WireVersion,
    /// When the publishing device published it; the newest of two epochs' manifests wins.
    pub issued_at_ms: u64,
    /// The account directory's revision it carries (its latest record's time): a device never
    /// replaces a manifest of a higher revision.
    pub revision: u64,
    /// BLAKE3 of the directory without hint addresses: siblings holding the same Spaces skip
    /// republishing while a copy is fresh, whatever addresses they know.
    pub content: [u8; 32],
    /// Fresh random per publication: it places the chunk records.
    pub generation: [u8; 16],
    pub chunks: u16,
    /// Total plaintext bytes of the chunks.
    pub bytes: u32,
    /// BLAKE3 of the concatenated chunk plaintexts, before padding.
    pub digest: [u8; 32],
    pub ext: OpaqueExtensions,
}

impl private::Sealed for SpaceDhtManifest {}
impl CanonicalBody for SpaceDhtManifest {
    const BODY_NAME: &'static str = "space-dht-manifest-v1";
    const MAX_BODY_BYTES: usize = 1 + 10 + 10 + 32 + 16 + 3 + 5 + 32 + 64;
    const MAX_EXTENSION_BYTES: usize = 64;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.chunks == 0
            || self.chunks > SPACE_DHT_MAX_CHUNKS
            || self.bytes == 0
            || self.bytes as usize > SPACE_RECOVERY_DIRECTORY_BYTES
        {
            return Err(CanonicalShapeError::new("invalid space dht manifest"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
