//! Canonical paged frontier sets for ADR 0055 scope generation identities.
//!
//! This proves a complete committed set, not signatures, causality or authority.
//! Admission must replay the retained signed predecessor closure separately.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{RoomOperationId, RoomScopeId},
    limits::{
        ROOM_SCOPE_FRONTIER_HEADS, ROOM_SCOPE_FRONTIER_MANIFEST_BYTES,
        ROOM_SCOPE_FRONTIER_PAGE_BYTES, ROOM_SCOPE_FRONTIER_PAGE_HEADS, ROOM_SCOPE_FRONTIER_PAGES,
    },
    wire::WireVersion,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopeFrontierPage {
    pub version: WireVersion,
    pub scope_id: RoomScopeId,
    pub total_heads: u32,
    pub page_index: u16,
    pub heads: BoundedVec<RoomOperationId, ROOM_SCOPE_FRONTIER_PAGE_HEADS>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopeFrontierManifest {
    pub version: WireVersion,
    pub scope_id: RoomScopeId,
    pub total_heads: u32,
    /// Page hashes in page-index order, never hash order.
    pub pages: BoundedVec<[u8; 32], ROOM_SCOPE_FRONTIER_PAGES>,
}

fn page_count(scope_id: RoomScopeId, total_heads: u32) -> Result<usize, RoomScopeFrontierError> {
    if scope_id.as_bytes() == &[0; 32] {
        return Err(RoomScopeFrontierError::InvalidScope);
    }
    if total_heads as usize > ROOM_SCOPE_FRONTIER_HEADS {
        return Err(RoomScopeFrontierError::TooManyHeads);
    }
    Ok((total_heads as usize).div_ceil(ROOM_SCOPE_FRONTIER_PAGE_HEADS))
}

fn validate_heads(heads: &[RoomOperationId]) -> Result<(), RoomScopeFrontierError> {
    if heads.iter().any(|head| head.as_bytes() == &[0; 32])
        || heads.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(RoomScopeFrontierError::InvalidHeadSet);
    }
    Ok(())
}

impl RoomScopeFrontierPage {
    pub fn validate_shape(&self) -> Result<(), RoomScopeFrontierError> {
        let count = page_count(self.scope_id, self.total_heads)?;
        let index = usize::from(self.page_index);
        if index >= count {
            return Err(RoomScopeFrontierError::InvalidPage);
        }
        let expected = (self.total_heads as usize - index * ROOM_SCOPE_FRONTIER_PAGE_HEADS)
            .min(ROOM_SCOPE_FRONTIER_PAGE_HEADS);
        if self.heads.len() != expected {
            return Err(RoomScopeFrontierError::InvalidPage);
        }
        validate_heads(self.heads.as_slice())
    }
}

impl RoomScopeFrontierManifest {
    pub fn validate_shape(&self) -> Result<(), RoomScopeFrontierError> {
        if self.pages.len() != page_count(self.scope_id, self.total_heads)?
            || self.pages.as_slice().iter().any(|hash| hash == &[0; 32])
        {
            return Err(RoomScopeFrontierError::InvalidManifest);
        }
        Ok(())
    }
}

macro_rules! frontier_body {
    ($body:ty, $name:literal, $limit:ident) => {
        impl private::Sealed for $body {}
        impl CanonicalBody for $body {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                <$body>::validate_shape(self)
                    .map_err(|_| CanonicalShapeError::new("invalid room scope frontier"))
            }
        }
    };
}

frontier_body!(
    RoomScopeFrontierPage,
    "room-scope-frontier-page-v1",
    ROOM_SCOPE_FRONTIER_PAGE_BYTES
);
frontier_body!(
    RoomScopeFrontierManifest,
    "room-scope-frontier-manifest-v1",
    ROOM_SCOPE_FRONTIER_MANIFEST_BYTES
);

pub fn derive_room_scope_frontier_page_hash(
    page: &RoomScopeFrontierPage,
) -> Result<[u8; 32], CanonicalWireError> {
    Ok(blake3::derive_key(
        IdentifierDomain::RoomScopeFrontierPage.as_str(),
        &encode_canonical_body(page)?,
    ))
}

pub fn derive_room_scope_frontier_commitment(
    manifest: &RoomScopeFrontierManifest,
) -> Result<[u8; 32], CanonicalWireError> {
    Ok(blake3::derive_key(
        IdentifierDomain::RoomScopeFrontier.as_str(),
        &encode_canonical_body(manifest)?,
    ))
}

/// Canonicalizes delivery order, but rejects duplicates rather than hiding them.
/// Empty frontier has one representation: a manifest with no pages.
pub fn build_room_scope_frontier(
    scope_id: RoomScopeId,
    heads: &[RoomOperationId],
) -> Result<(RoomScopeFrontierManifest, Vec<RoomScopeFrontierPage>), RoomScopeFrontierError> {
    if heads.len() > ROOM_SCOPE_FRONTIER_HEADS {
        return Err(RoomScopeFrontierError::TooManyHeads);
    }
    let total_heads = heads.len() as u32;
    page_count(scope_id, total_heads)?;
    let mut sorted = heads.to_vec();
    sorted.sort_unstable();
    validate_heads(&sorted)?;
    let mut pages = Vec::new();
    let mut hashes = Vec::new();
    for (index, chunk) in sorted.chunks(ROOM_SCOPE_FRONTIER_PAGE_HEADS).enumerate() {
        let page = RoomScopeFrontierPage {
            version: WireVersion::new(),
            scope_id,
            total_heads,
            page_index: index as u16,
            heads: BoundedVec::new(chunk.to_vec())
                .map_err(|_| RoomScopeFrontierError::InvalidPage)?,
        };
        hashes.push(derive_room_scope_frontier_page_hash(&page)?);
        pages.push(page);
    }
    let manifest = RoomScopeFrontierManifest {
        version: WireVersion::new(),
        scope_id,
        total_heads,
        pages: BoundedVec::new(hashes).map_err(|_| RoomScopeFrontierError::InvalidManifest)?,
    };
    manifest.validate_shape()?;
    Ok((manifest, pages))
}

/// Verifies exact page coverage and global ordering before returning any heads.
/// Missing pages are incomplete evidence; no generation may be admitted from it.
pub fn verify_room_scope_frontier(
    manifest: &RoomScopeFrontierManifest,
    pages: &[RoomScopeFrontierPage],
) -> Result<Vec<RoomOperationId>, RoomScopeFrontierError> {
    manifest.validate_shape()?;
    if pages.len() > manifest.pages.len() {
        return Err(RoomScopeFrontierError::InvalidPageSet);
    }
    let mut ordered = BTreeMap::new();
    for page in pages {
        page.validate_shape()?;
        if page.scope_id != manifest.scope_id
            || page.total_heads != manifest.total_heads
            || ordered.insert(page.page_index, page).is_some()
        {
            return Err(RoomScopeFrontierError::InvalidPageSet);
        }
        if derive_room_scope_frontier_page_hash(page)?
            != manifest.pages.as_slice()[usize::from(page.page_index)]
        {
            return Err(RoomScopeFrontierError::PageHashMismatch);
        }
    }
    if ordered.len() != manifest.pages.len() {
        return Err(RoomScopeFrontierError::MissingPages);
    }
    let mut heads = Vec::with_capacity(manifest.total_heads as usize);
    for page in ordered.values() {
        heads.extend_from_slice(page.heads.as_slice());
    }
    validate_heads(&heads)?;
    Ok(heads)
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopeFrontierError {
    #[error("frontier scope is zero")]
    InvalidScope,
    #[error("frontier exceeds the head-set bound")]
    TooManyHeads,
    #[error("frontier heads must be nonzero and strictly ordered")]
    InvalidHeadSet,
    #[error("invalid canonical frontier page")]
    InvalidPage,
    #[error("invalid canonical frontier manifest")]
    InvalidManifest,
    #[error("frontier page scope, count, index or uniqueness differs")]
    InvalidPageSet,
    #[error("frontier page commitment mismatch")]
    PageHashMismatch,
    #[error("frontier pages are missing")]
    MissingPages,
    #[error(transparent)]
    Encoding(#[from] CanonicalWireError),
}
