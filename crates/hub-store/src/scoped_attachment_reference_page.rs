//! Bounded enumeration of already-derived scoped attachment-reference hints.
//!
//! This is an M2 prerequisite, not a mirror producer. No reference here grants
//! download, retention or channel access. Callers must re-resolve the current
//! referencing message, history entitlement and immutable attachment origin.
//! The existing table is keyed (topic, origin, create). One read visits at most
//! MAX_SCOPED_ATTACHMENT_REFERENCE_PAGE + 1 rows, independent of history size.
//! A cursor is encodable but is NOT durably stored by this API. New references
//! inserted below a cursor require an invalidation-driven rescan/change queue;
//! reaching the current end is not a promise that a topic is fully mirrored.
use hub_core::ids::{RoomOperationId, RoomScopeId};

use crate::{RoomScopedAdmissionError, RoomScopedIndexTable, Store};

pub const MAX_SCOPED_ATTACHMENT_REFERENCE_PAGE: usize = 64;
const KEY_BYTES: usize = 96;
const CURSOR_BYTES: usize = 98;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentReferenceCandidate {
    pub origin_operation_id: RoomOperationId,
    pub create_operation_id: RoomOperationId,
}

/// Opaque key position, bound to one exact topic. No authority is encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentReferenceCursor {
    key: [u8; KEY_BYTES],
}

impl ScopedAttachmentReferenceCursor {
    pub fn encode(self) -> [u8; CURSOR_BYTES] {
        let mut bytes = [0; CURSOR_BYTES];
        bytes[..2].copy_from_slice(&1u16.to_be_bytes());
        bytes[2..].copy_from_slice(&self.key);
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ScopedAttachmentReferencePageError> {
        if bytes.len() != CURSOR_BYTES || bytes[..2] != 1u16.to_be_bytes() {
            return Err(ScopedAttachmentReferencePageError::InvalidCursor);
        }
        let key = bytes[2..]
            .try_into()
            .map_err(|_| ScopedAttachmentReferencePageError::InvalidCursor)?;
        Ok(Self { key })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentReferencePage {
    pub candidates: Vec<ScopedAttachmentReferenceCandidate>,
    /// Last returned key, or the incoming position for an empty page.
    /// Persist this only with the future worker's own durable checkpoint.
    pub resume_after: Option<ScopedAttachmentReferenceCursor>,
    /// Another row existed in this read, not a timeless completeness statement.
    pub has_more: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ScopedAttachmentReferencePageError {
    #[error(transparent)]
    Index(#[from] RoomScopedAdmissionError),
    #[error("scoped attachment reference cursor is invalid or belongs to another topic")]
    InvalidCursor,
    #[error("scoped attachment reference index row is invalid")]
    InvalidRecord,
}

impl Store {
    /// Enumerates bounded hints without decrypting a channel or scanning its
    /// history. Limit is clamped to 1..=64. Resume is strictly exclusive even if
    /// the previous key was deleted since the last page. This API changes no row.
    pub fn scoped_attachment_reference_page(
        &self,
        topic: RoomScopeId,
        after: Option<ScopedAttachmentReferenceCursor>,
        limit: usize,
    ) -> Result<ScopedAttachmentReferencePage, ScopedAttachmentReferencePageError> {
        let limit = limit.clamp(1, MAX_SCOPED_ATTACHMENT_REFERENCE_PAGE);
        let mut start = [0; KEY_BYTES];
        let mut end = [u8::MAX; KEY_BYTES];
        start[..32].copy_from_slice(topic.as_bytes());
        end[..32].copy_from_slice(topic.as_bytes());
        if let Some(cursor) = after {
            if &cursor.key[..32] != topic.as_bytes() {
                return Err(ScopedAttachmentReferencePageError::InvalidCursor);
            }
            start = cursor.key;
            // Increment only the origin/create suffix. Exhaustion must not
            // spill into another topic or wrap back to its first record.
            let mut advanced = false;
            for byte in start[32..].iter_mut().rev() {
                if *byte != u8::MAX {
                    *byte += 1;
                    advanced = true;
                    break;
                }
                *byte = 0;
            }
            if !advanced {
                return Ok(ScopedAttachmentReferencePage {
                    candidates: Vec::new(),
                    resume_after: after,
                    has_more: false,
                });
            }
        }
        let rows = self.room_scoped_index_range(
            RoomScopedIndexTable::AttachmentRefs,
            &start,
            &end,
            limit + 1,
        )?;
        let has_more = rows.len() > limit;
        let mut candidates = Vec::with_capacity(rows.len().min(limit));
        let mut resume_after = after;
        for (key, value) in rows.into_iter().take(limit) {
            if key.len() != KEY_BYTES || &key[..32] != topic.as_bytes() || !value.is_empty() {
                return Err(ScopedAttachmentReferencePageError::InvalidRecord);
            }
            let key: [u8; KEY_BYTES] = key
                .try_into()
                .map_err(|_| ScopedAttachmentReferencePageError::InvalidRecord)?;
            let origin_operation_id = RoomOperationId::from_bytes(
                key[32..64]
                    .try_into()
                    .map_err(|_| ScopedAttachmentReferencePageError::InvalidRecord)?,
            );
            let create_operation_id = RoomOperationId::from_bytes(
                key[64..96]
                    .try_into()
                    .map_err(|_| ScopedAttachmentReferencePageError::InvalidRecord)?,
            );
            candidates.push(ScopedAttachmentReferenceCandidate {
                origin_operation_id,
                create_operation_id,
            });
            resume_after = Some(ScopedAttachmentReferenceCursor { key });
        }
        Ok(ScopedAttachmentReferencePage {
            candidates,
            resume_after,
            has_more,
        })
    }
}

#[cfg(test)]
mod tests;
