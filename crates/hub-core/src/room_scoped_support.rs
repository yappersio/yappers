//! Immutable support enumeration. Neither pages nor cursors establish authority.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::RoomOperationId,
    room_scope::RoomScopeIdBody,
    room_scoped_recovery::RoomScopedRecoveryTarget,
    wire::{SparseMerkleRoot, WireVersion},
};

mod proof;
pub use proof::{RoomScopedSupportTreeHasher, verify_room_scoped_support_page};

pub const ROOM_SCOPED_SUPPORT_PAGE_RECORDS: usize = 128;
pub const ROOM_SCOPED_SUPPORT_RECORD_BYTES: usize = 166;
pub const ROOM_SCOPED_SUPPORT_PAGE_BYTES: usize = 21_502;
pub const ROOM_SCOPED_SUPPORT_MANIFEST_BYTES: usize = 284;
pub const ROOM_SCOPED_SUPPORT_CURSOR_BYTES: usize = 274;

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSupportPage {
    pub version: WireVersion,
    pub target: RoomScopedRecoveryTarget,
    pub total_records: u64,
    pub page_index: u64,
    pub records: BoundedVec<RoomScopedSupportOperation, ROOM_SCOPED_SUPPORT_PAGE_RECORDS>,
}

/// No flat page-hash list: retained history is not limited by a manifest vector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSupportManifest {
    pub version: WireVersion,
    pub target: RoomScopedRecoveryTarget,
    pub total_records: u64,
    pub page_count: u64,
    pub page_tree_root: SparseMerkleRoot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSupportCursor {
    pub version: WireVersion,
    pub target: RoomScopedRecoveryTarget,
    pub manifest_digest: [u8; 32],
    pub next_page_index: u64,
}

pub fn room_scoped_support_page_count(total: u64) -> Result<u64, RoomScopedSupportError> {
    if total == 0 {
        return Err(RoomScopedSupportError::InvalidCounts);
    }
    let width = ROOM_SCOPED_SUPPORT_PAGE_RECORDS as u64;
    Ok(total / width + u64::from(total % width != 0))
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

macro_rules! canonical {
    ($ty:ty, $name:literal, $limit:expr) => {
        impl private::Sealed for $ty {}
        impl CanonicalBody for $ty {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                self.validate_shape()
                    .map_err(|_| CanonicalShapeError::new("invalid scoped support body"))
            }
        }
    };
}
canonical!(
    RoomScopedSupportOperation,
    "room-scoped-support-operation-v1",
    ROOM_SCOPED_SUPPORT_RECORD_BYTES
);
canonical!(
    RoomScopedSupportPage,
    "room-scoped-support-page-v1",
    ROOM_SCOPED_SUPPORT_PAGE_BYTES
);
canonical!(
    RoomScopedSupportManifest,
    "room-scoped-support-manifest-v1",
    ROOM_SCOPED_SUPPORT_MANIFEST_BYTES
);
canonical!(
    RoomScopedSupportCursor,
    "room-scoped-support-cursor-v1",
    ROOM_SCOPED_SUPPORT_CURSOR_BYTES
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
