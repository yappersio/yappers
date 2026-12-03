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
use redb::ReadableDatabase;
use std::ops::Bound;

use crate::{RoomScopedAdmissionError, Store};

/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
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
    pub fn topic(self) -> RoomScopeId {
        RoomScopeId::from_bytes(self.key[..32].try_into().expect("fixed cursor"))
    }
    /// The reference at this position: its origin and referencing create.
    pub fn candidate(self) -> ScopedAttachmentReferenceCandidate {
        ScopedAttachmentReferenceCandidate {
            origin_operation_id: RoomOperationId::from_bytes(
                self.key[32..64].try_into().expect("fixed cursor"),
            ),
            create_operation_id: RoomOperationId::from_bytes(
                self.key[64..96].try_into().expect("fixed cursor"),
            ),
        }
    }
    /// Worker-only progress position for an already proven empty topic.
    pub fn empty_topic(topic: RoomScopeId) -> Self {
        let mut key = [0; KEY_BYTES];
        key[..32].copy_from_slice(topic.as_bytes());
        Self { key }
    }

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
        self.attachment_reference_page(topic, None, after, limit)
    }
    /// Exact origin prefix; position token remains scoped to topic+origin.
    pub fn scoped_attachment_origin_reference_page(
        &self,
        topic: RoomScopeId,
        origin: RoomOperationId,
        after: Option<ScopedAttachmentReferenceCursor>,
        limit: usize,
    ) -> Result<ScopedAttachmentReferencePage, ScopedAttachmentReferencePageError> {
        self.attachment_reference_page(topic, Some(origin), after, limit)
    }
    fn attachment_reference_page(
        &self,
        topic: RoomScopeId,
        origin: Option<RoomOperationId>,
        after: Option<ScopedAttachmentReferenceCursor>,
        limit: usize,
    ) -> Result<ScopedAttachmentReferencePage, ScopedAttachmentReferencePageError> {
        let limit = limit.clamp(1, MAX_SCOPED_ATTACHMENT_REFERENCE_PAGE);
        let mut start = [0; KEY_BYTES];
        start[..32].copy_from_slice(topic.as_bytes());
        let mut prefix = topic.as_bytes().to_vec();
        if let Some(origin) = origin {
            prefix.extend_from_slice(origin.as_bytes());
        }
        if let Some(cursor) = after {
            if !cursor.key.starts_with(&prefix) {
                return Err(ScopedAttachmentReferencePageError::InvalidCursor);
            }
            start = cursor.key;
        }
        // Exact 32-byte topic prefix includes malformed short/overlong keys;
        // validate raw widths BEFORE any copy and visit only limit+one rows.
        let read = self
            .database()
            .begin_read()
            .map_err(crate::StoreError::from)
            .map_err(RoomScopedAdmissionError::from)?;
        let table = read
            .open_table(crate::schema::ROOM_SCOPED_ATTACHMENT_REFS)
            .map_err(crate::StoreError::from)
            .map_err(RoomScopedAdmissionError::from)?;
        let lower = if after.is_some() {
            Bound::Excluded(start.as_slice())
        } else {
            Bound::Included(prefix.as_slice())
        };
        let mut upper = prefix.clone();
        let mut incremented = false;
        for index in (0..upper.len()).rev() {
            if upper[index] != u8::MAX {
                upper[index] += 1;
                upper[index + 1..].fill(0);
                incremented = true;
                break;
            }
        }
        let upper_bound = if incremented {
            Bound::Excluded(upper.as_slice())
        } else {
            Bound::Unbounded
        };
        let mut candidates = Vec::with_capacity(limit);
        let mut resume_after = after;
        let mut has_more = false;
        for (position, item) in table
            .range::<&[u8]>((lower, upper_bound))
            .map_err(crate::StoreError::from)
            .map_err(RoomScopedAdmissionError::from)?
            .take(limit + 1)
            .enumerate()
        {
            let (key, value) = item
                .map_err(crate::StoreError::from)
                .map_err(RoomScopedAdmissionError::from)?;
            if key.value().len() != KEY_BYTES
                || !key.value().starts_with(&prefix)
                || !value.value().is_empty()
            {
                return Err(ScopedAttachmentReferencePageError::InvalidRecord);
            }
            if position == limit {
                has_more = true;
                break;
            }
            let key: [u8; KEY_BYTES] = key.value().try_into().expect("validated fixed width");
            candidates.push(ScopedAttachmentReferenceCandidate {
                origin_operation_id: RoomOperationId::from_bytes(
                    key[32..64].try_into().expect("fixed cursor"),
                ),
                create_operation_id: RoomOperationId::from_bytes(
                    key[64..96].try_into().expect("fixed cursor"),
                ),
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
