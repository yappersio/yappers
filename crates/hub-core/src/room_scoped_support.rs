//! Immutable support enumeration. Neither pages nor cursors establish authority.

use crate::codec::canonical_body;
use std::fmt;

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalWireError, encode_canonical_body, private},
    domains::IdentifierDomain,
    ids::RoomOperationId,
    room_scope::RoomScopeIdBody,
    room_scoped_document::{
        RoomScopedDocumentIdBody, RoomScopedSnapshotCommitment,
        derive_room_scoped_snapshot_commitment,
    },
    room_scoped_recovery::RoomScopedRecoveryTarget,
    wire::{SparseMerkleRoot, WireVersion},
};

mod proof;
pub use proof::{RoomScopedSupportTreeHasher, verify_room_scoped_support_page};

pub const ROOM_SCOPED_SUPPORT_PAGE_RECORDS: usize = 128;
pub const ROOM_SCOPED_SUPPORT_OPERATION_BYTES: usize = 166;
pub const ROOM_SCOPED_SUPPORT_DOCUMENT_BYTES: usize = 449;
pub const ROOM_SCOPED_SUPPORT_RECORD_BYTES: usize = 450;
pub const ROOM_SCOPED_SUPPORT_PAGE_BYTES: usize = 57_856;
pub const ROOM_SCOPED_SUPPORT_MANIFEST_BYTES: usize = 284 + crate::limits::SMALL_EXTENSION_BYTES;
pub const ROOM_SCOPED_SUPPORT_CURSOR_BYTES: usize = 274 + crate::limits::SMALL_EXTENSION_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSupportOperation {
    pub version: WireVersion,
    pub scope: RoomScopeIdBody,
    pub operation_id: RoomOperationId,
}
impl RoomScopedSupportOperation {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSupportError> {
        self.scope
            .validate_shape()
            .map_err(|_| RoomScopedSupportError::InvalidRecord)?;
        if self.operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedSupportError::InvalidRecord);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSupportDocument {
    pub version: WireVersion,
    pub document: RoomScopedDocumentIdBody,
    pub snapshot_commitment: [u8; 32],
}

impl RoomScopedSupportDocument {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSupportError> {
        self.document
            .validate_shape()
            .map_err(|_| RoomScopedSupportError::InvalidRecord)?;
        if self.snapshot_commitment == [0; 32] {
            return Err(RoomScopedSupportError::InvalidRecord);
        }
        Ok(())
    }

    /// Checks exact immutable snapshot identity and commitment only.
    pub fn validate_snapshot_context(
        &self,
        snapshot: &RoomScopedSnapshotCommitment,
    ) -> Result<(), RoomScopedSupportError> {
        self.validate_shape()?;
        if snapshot.document != self.document
            || derive_room_scoped_snapshot_commitment(snapshot)? != self.snapshot_commitment
        {
            return Err(RoomScopedSupportError::InvalidRecord);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Bounded support records stay allocation-free and Copy.
#[allow(clippy::large_enum_variant)]
pub enum RoomScopedSupportRecord {
    Operation(RoomScopedSupportOperation),
    Document(RoomScopedSupportDocument),
}

impl RoomScopedSupportRecord {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSupportError> {
        match self {
            Self::Operation(operation) => operation.validate_shape(),
            Self::Document(document) => document.validate_shape(),
        }
    }

    #[must_use]
    pub const fn scope(&self) -> &RoomScopeIdBody {
        match self {
            Self::Operation(operation) => &operation.scope,
            Self::Document(document) => &document.document.scope,
        }
    }

    #[must_use]
    pub const fn as_operation(&self) -> Option<&RoomScopedSupportOperation> {
        match self {
            Self::Operation(operation) => Some(operation),
            Self::Document(_) => None,
        }
    }

    #[must_use]
    pub const fn as_document(&self) -> Option<&RoomScopedSupportDocument> {
        match self {
            Self::Document(document) => Some(document),
            Self::Operation(_) => None,
        }
    }
}

impl From<RoomScopedSupportOperation> for RoomScopedSupportRecord {
    fn from(value: RoomScopedSupportOperation) -> Self {
        Self::Operation(value)
    }
}

impl From<RoomScopedSupportDocument> for RoomScopedSupportRecord {
    fn from(value: RoomScopedSupportDocument) -> Self {
        Self::Document(value)
    }
}

impl Serialize for RoomScopedSupportRecord {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(2)?;
        match self {
            Self::Operation(operation) => {
                tuple.serialize_element(&1_u16)?;
                tuple.serialize_element(operation)?;
            }
            Self::Document(document) => {
                tuple.serialize_element(&2_u16)?;
                tuple.serialize_element(document)?;
            }
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for RoomScopedSupportRecord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RecordVisitor;

        impl<'de> Visitor<'de> for RecordVisitor {
            type Value = RoomScopedSupportRecord;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged scoped support record")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let tag = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                match tag {
                    1 => sequence
                        .next_element::<RoomScopedSupportOperation>()?
                        .map(RoomScopedSupportRecord::Operation)
                        .ok_or_else(|| de::Error::invalid_length(1, &self)),
                    2 => sequence
                        .next_element::<RoomScopedSupportDocument>()?
                        .map(RoomScopedSupportRecord::Document)
                        .ok_or_else(|| de::Error::invalid_length(1, &self)),
                    _ => Err(de::Error::custom("unknown scoped support record tag")),
                }
            }
        }

        deserializer.deserialize_tuple(2, RecordVisitor)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSupportPage {
    pub version: WireVersion,
    pub target: RoomScopedRecoveryTarget,
    pub total_records: u64,
    pub page_index: u64,
    pub records: BoundedVec<RoomScopedSupportRecord, ROOM_SCOPED_SUPPORT_PAGE_RECORDS>,
    pub ext: crate::codec::OpaqueExtensions,
}

/// No flat page-hash list: retained history is not limited by a manifest vector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSupportManifest {
    pub version: WireVersion,
    pub target: RoomScopedRecoveryTarget,
    pub total_records: u64,
    pub page_count: u64,
    pub page_tree_root: SparseMerkleRoot,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSupportCursor {
    pub version: WireVersion,
    pub target: RoomScopedRecoveryTarget,
    pub manifest_digest: [u8; 32],
    pub next_page_index: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

pub fn room_scoped_support_page_count(total: u64) -> Result<u64, RoomScopedSupportError> {
    if total == 0 {
        return Err(RoomScopedSupportError::InvalidCounts);
    }
    let width = ROOM_SCOPED_SUPPORT_PAGE_RECORDS as u64;
    Ok(total / width + u64::from(!total.is_multiple_of(width)))
}

impl RoomScopedSupportPage {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSupportError> {
        self.target
            .validate_shape()
            .map_err(|_| RoomScopedSupportError::InvalidTarget)?;
        let count = room_scoped_support_page_count(self.total_records)?;
        if self.page_index >= count {
            return Err(RoomScopedSupportError::InvalidCounts);
        }
        let remainder = self.total_records % ROOM_SCOPED_SUPPORT_PAGE_RECORDS as u64;
        let expected = if self.page_index == count - 1 && remainder != 0 {
            remainder as usize
        } else {
            ROOM_SCOPED_SUPPORT_PAGE_RECORDS
        };
        if self.records.len() != expected {
            return Err(RoomScopedSupportError::InvalidCounts);
        }
        let mut previous: Option<Vec<u8>> = None;
        for record in self.records.as_slice() {
            let bytes = encode_canonical_body(record)?;
            if previous.as_ref().is_some_and(|last| last >= &bytes) {
                return Err(RoomScopedSupportError::InvalidOrder);
            }
            previous = Some(bytes);
        }
        Ok(())
    }
}

impl RoomScopedSupportManifest {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSupportError> {
        self.target
            .validate_shape()
            .map_err(|_| RoomScopedSupportError::InvalidTarget)?;
        if self.page_count != room_scoped_support_page_count(self.total_records)?
            || self.page_tree_root.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedSupportError::InvalidCounts);
        }
        Ok(())
    }
}

impl RoomScopedSupportCursor {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSupportError> {
        self.target
            .validate_shape()
            .map_err(|_| RoomScopedSupportError::InvalidTarget)?;
        if self.manifest_digest == [0; 32] || self.next_page_index == 0 {
            return Err(RoomScopedSupportError::InvalidCursor);
        }
        Ok(())
    }
    /// Checks immutable enumeration identity, not that earlier pages were received.
    pub fn validate_context(
        &self,
        manifest: &RoomScopedSupportManifest,
    ) -> Result<(), RoomScopedSupportError> {
        self.validate_shape()?;
        manifest.validate_shape()?;
        if self.target != manifest.target
            || self.manifest_digest != derive_room_scoped_support_manifest_digest(manifest)?
            || self.next_page_index >= manifest.page_count
        {
            return Err(RoomScopedSupportError::InvalidCursor);
        }
        Ok(())
    }
}

pub fn derive_room_scoped_support_page_hash(
    page: &RoomScopedSupportPage,
) -> Result<[u8; 32], CanonicalWireError> {
    Ok(blake3::derive_key(
        IdentifierDomain::RoomScopedSupportPage.as_str(),
        &encode_canonical_body(page)?,
    ))
}
pub fn derive_room_scoped_support_manifest_digest(
    manifest: &RoomScopedSupportManifest,
) -> Result<[u8; 32], CanonicalWireError> {
    Ok(blake3::derive_key(
        IdentifierDomain::RoomScopedSupportManifest.as_str(),
        &encode_canonical_body(manifest)?,
    ))
}

#[derive(Serialize, Deserialize)]
struct PageKey {
    version: WireVersion,
    index: u64,
}
impl private::Sealed for PageKey {}
impl CanonicalBody for PageKey {
    const BODY_NAME: &'static str = "room-scoped-support-page-key-v1";
    const MAX_BODY_BYTES: usize = 11;
}
pub fn derive_room_scoped_support_page_key(index: u64) -> Result<[u8; 32], CanonicalWireError> {
    Ok(blake3::derive_key(
        IdentifierDomain::RoomScopedSupportPageKey.as_str(),
        &encode_canonical_body(&PageKey {
            version: WireVersion::new(),
            index,
        })?,
    ))
}

canonical_body!(
    RoomScopedSupportOperation,
    "room-scoped-support-operation-v1",
    ROOM_SCOPED_SUPPORT_OPERATION_BYTES,
    RoomScopedSupportOperation::validate_shape
);
canonical_body!(
    RoomScopedSupportDocument,
    "room-scoped-support-document-v1",
    ROOM_SCOPED_SUPPORT_DOCUMENT_BYTES,
    RoomScopedSupportDocument::validate_shape
);
canonical_body!(
    RoomScopedSupportRecord,
    "room-scoped-support-record-v1",
    ROOM_SCOPED_SUPPORT_RECORD_BYTES,
    RoomScopedSupportRecord::validate_shape
);
canonical_body!(
    RoomScopedSupportPage,
    "room-scoped-support-page-v1",
    ROOM_SCOPED_SUPPORT_PAGE_BYTES,
    RoomScopedSupportPage::validate_shape
; ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    RoomScopedSupportManifest,
    "room-scoped-support-manifest-v1",
    ROOM_SCOPED_SUPPORT_MANIFEST_BYTES,
    RoomScopedSupportManifest::validate_shape
; ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    RoomScopedSupportCursor,
    "room-scoped-support-cursor-v1",
    ROOM_SCOPED_SUPPORT_CURSOR_BYTES,
    RoomScopedSupportCursor::validate_shape
; ext = crate::limits::SMALL_EXTENSION_BYTES
);

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedSupportError {
    #[error("invalid support record")]
    InvalidRecord,
    #[error("invalid support target")]
    InvalidTarget,
    #[error("invalid support page counts")]
    InvalidCounts,
    #[error("support records are not in strict canonical byte order")]
    InvalidOrder,
    #[error("support cursor does not match immutable enumeration")]
    InvalidCursor,
    #[error("invalid support page proof")]
    InvalidProof,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}
