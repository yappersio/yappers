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
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, extensions, private,
    },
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

/// The most compact entries one DHT leaf page carries. Leaves usually end earlier, at a
/// content-defined boundary (see [`SPACE_DHT_LEAF_SPLIT`]), and only their encoded bytes force
/// an earlier cut.
pub const SPACE_DHT_LEAF_ENTRIES: usize = 4;
/// The first-byte ceiling of BLAKE3 of an entry's `room_id` that ends its leaf. About one
/// entry in three ends a leaf, so a join or leave regroups the entries around it rather than
/// shifting every later leaf.
pub const SPACE_DHT_LEAF_SPLIT: u8 = 85;
/// The most child page ids one internal DHT page names.
pub const SPACE_DHT_FANOUT: usize = 16;
/// The deepest page tree this format accepts: 16^8 leaves is far above the 1,024-Space bound.
pub const SPACE_DHT_MAX_LEVEL: u8 = 8;
/// The most unique page records one publication may name. A 1,024-entry tree needs about 550
/// at the worst packing; this is a defensive fetch bound.
pub const SPACE_DHT_MAX_PAGES: u16 = 4_096;
/// The sealed plaintext every page record is padded to: a two-byte body length, the
/// canonical page, then zero padding. Sealing adds its 40-byte nonce and tag, exactly the
/// 640-byte Mainline/pkarr record ceiling.
pub const SPACE_DHT_PAGE_PLAINTEXT_BYTES: usize = 600;
/// The most bytes a page's canonical body may take; the other two bytes of the padded
/// plaintext carry its length.
pub const SPACE_DHT_PAGE_BODY_BYTES: usize = SPACE_DHT_PAGE_PLAINTEXT_BYTES - 2;
/// The longest relay URL a compact DHT hint keeps. A longer one is dropped; the endpoint id
/// still names the member, and the account's other restore paths may resolve it.
pub const SPACE_DHT_HINT_RELAY_URL_BYTES: usize = 96;

/// One compact member hint a words-only restore needs to dial a Space: the account, one
/// device endpoint and, when it fits, the relay it was last known at. No direct addresses:
/// privacy mode shares none, and the DHT path is relay-only there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceDhtHint {
    pub account_id: AccountId,
    pub endpoint_id: IrohEndpointId,
    pub relay_url: Option<BoundedString<SPACE_DHT_HINT_RELAY_URL_BYTES>>,
}

/// One Space as the DHT path carries it: the room and membership incarnation a restore needs
/// to merge a candidate, its kind and join time, and one minimal hint. The full fold entry
/// (up to four hints with direct addresses) stays in the mailbox and friend paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceDhtEntry {
    pub room_id: RoomId,
    pub membership_operation_id: RoomOperationId,
    pub kind: SpaceKind,
    pub joined_at_ms: u64,
    /// One member to dial; `None` for a Space this account created and no other member has
    /// joined yet. The candidate still lists it; it simply has nowhere to fetch from until a
    /// member appears or another source names one.
    pub hint: Option<SpaceDhtHint>,
}

impl private::Sealed for SpaceDhtEntry {}
impl CanonicalBody for SpaceDhtEntry {
    const BODY_NAME: &'static str = "space-dht-entry-v1";
    const MAX_BODY_BYTES: usize = 256;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.room_id.as_bytes().iter().all(|byte| *byte == 0)
            || self
                .membership_operation_id
                .as_bytes()
                .iter()
                .all(|byte| *byte == 0)
            || self.hint.as_ref().is_some_and(|hint| {
                hint.account_id.as_bytes().iter().all(|byte| *byte == 0)
                    || hint.endpoint_id.as_bytes().iter().all(|byte| *byte == 0)
            })
        {
            return Err(CanonicalShapeError::new("invalid space dht entry"));
        }
        Ok(())
    }
}

/// One page of the DHT directory's content-addressed Merkle tree. Level 0 is a leaf and holds
/// entries; every level above holds the child page ids in [`SPACE_DHT_FANOUT`] slots. A page's
/// id is BLAKE3 of its canonical plaintext, so every parent commits to the exact bytes below
/// it: pages from another publication cannot be mixed in, and an unchanged subtree keeps its
/// id (and therefore its pkarr key) across publications. The parent's child order gives a
/// page's position; pages carry no position of their own, so inserting an entry does not
/// change every later page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceDhtPage {
    pub version: WireVersion,
    pub level: u8,
    /// Level 0 only; strictly ascending by `(room_id, membership_operation_id)`. Leaves end
    /// at content-defined boundaries (see [`SPACE_DHT_LEAF_SPLIT`]).
    pub entries: BoundedVec<SpaceDhtEntry, SPACE_DHT_LEAF_ENTRIES>,
    /// Levels above 0 only, in directory order.
    pub children: BoundedVec<[u8; 32], SPACE_DHT_FANOUT>,
    pub ext: OpaqueExtensions,
}

impl private::Sealed for SpaceDhtPage {}
impl CanonicalBody for SpaceDhtPage {
    const BODY_NAME: &'static str = "space-dht-page-v1";
    const MAX_BODY_BYTES: usize = SPACE_DHT_PAGE_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = 8;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.level > SPACE_DHT_MAX_LEVEL {
            return Err(CanonicalShapeError::new("invalid space dht page"));
        }
        if self.level == 0 {
            if self.entries.is_empty() || !self.children.is_empty() {
                return Err(CanonicalShapeError::new("invalid space dht leaf"));
            }
            let entries = self.entries.as_slice();
            if entries.windows(2).any(|pair| match pair {
                [first, second] => {
                    (first.room_id, first.membership_operation_id)
                        >= (second.room_id, second.membership_operation_id)
                }
                _ => false,
            }) {
                return Err(CanonicalShapeError::new(
                    "space dht leaf entries are not strictly ascending",
                ));
            }
        } else if self.children.is_empty() || !self.entries.is_empty() {
            return Err(CanonicalShapeError::new("invalid space dht node"));
        } else {
            let mut seen = std::collections::BTreeSet::new();
            if self
                .children
                .as_slice()
                .iter()
                .any(|child| child == &[0; 32] || !seen.insert(*child))
            {
                return Err(CanonicalShapeError::new(
                    "space dht node repeats or zeroes a child",
                ));
            }
        }
        Ok(())
    }
}

extensions! {
    /// Optional manifest facts. Every field is ignorable.
    pub struct SpaceDhtManifestExt {
        /// This publication wrote every page record in the tree, not only changed ones. A
        /// sibling's scheduled refresh may stand down while this manifest is fresh.
        2 => full_page_set: bool,
    }
}

/// Path 3's small manifest: the content-addressed root of one publication's page tree, the
/// directory revision and entry count, and BLAKE3 of the entries with relay addresses stripped
/// (siblings holding the same Spaces skip a republish while a copy is fresh).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceDhtManifest {
    pub version: WireVersion,
    /// When the publishing device published it; a tie on `revision` is broken by this.
    pub issued_at_ms: u64,
    /// The account directory's revision it carries: a device never replaces a higher revision.
    pub revision: u64,
    /// BLAKE3 of the canonical compact entries with relay addresses stripped.
    pub content: [u8; 32],
    /// BLAKE3 of the canonical root page.
    pub root: [u8; 32],
    /// The root's level: 0 when one leaf is the whole directory.
    pub root_level: u8,
    /// Compact entries in the tree.
    pub entries: u16,
    /// Unique page records the tree holds (the manifest itself not counted).
    pub records: u16,
    pub ext: SpaceDhtManifestExt,
}

impl private::Sealed for SpaceDhtManifest {}
impl CanonicalBody for SpaceDhtManifest {
    const BODY_NAME: &'static str = "space-dht-manifest-v1";
    const MAX_BODY_BYTES: usize = 192;
    const MAX_EXTENSION_BYTES: usize = 64;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.entries == 0
            || usize::from(self.entries) > SPACE_DIRECTORY_ROOMS
            || self.records == 0
            || self.records > SPACE_DHT_MAX_PAGES
            || self.root_level > SPACE_DHT_MAX_LEVEL
        {
            return Err(CanonicalShapeError::new("invalid space dht manifest"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
