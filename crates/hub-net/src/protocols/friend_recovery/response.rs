//! Complete immutable history is paginated lazily under the retained body and frame caps.
use super::*;
use hub_core::{
    friend_recovery::{RecoveryReadPage, RecoveryReadSnapshot},
    governance::GovernanceEnvelope,
    manifest_authority::{ManifestAuthorityCommitment, ManifestAuthorityPageEnvelopes},
    wire::WireVersion,
};
use std::sync::Arc;

/// One terminal absence or the snapshot followed by its incremental pages.
pub enum FriendRecoveryResponse {
    /// No held complete closure/card matches the verified root's selection.
    NotFound,
    /// Complete immutable evidence, with a declared bounded page stream.
    History {
        /// Snapshot bound to this exact verified request and TLS endpoints.
        snapshot: Box<RecoveryReadSnapshot>,
        /// Incremental pages; producing an inconsistent page aborts only this stream.
        pages: RecoveryReadPages,
    },
}
impl FriendRecoveryResponse {
    /// Validates the exact closure and sizes its pages without retaining a second
    /// complete page collection. Stored authority was verified before this boundary;
    /// the receiving root independently verifies every operation again.
    pub fn from_history(
        snapshot: RecoveryReadSnapshot,
        operations: &[GovernanceEnvelope],
        limit: u16,
    ) -> Result<Self, FriendRecoveryServiceError> {
        if !(1..=512).contains(&limit)
            || operations.is_empty()
            || operations.windows(2).any(|pair| {
                pair.first().zip(pair.get(1)).is_some_and(|(a, b)| {
                    a.unsigned.governance_op_id >= b.unsigned.governance_op_id
                })
            })
            || ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &snapshot.manifest,
                operations,
            )
            .map_err(|_| FriendRecoveryServiceError::InvalidResponse)?
                != snapshot.commitment
        {
            return Err(FriendRecoveryServiceError::InvalidResponse);
        }
        let mut source = HistoryPages {
            snapshot: Arc::new(snapshot.clone()),
            operations: operations.to_vec().into(),
            cursor: 0,
            index: 0,
            limit: usize::from(limit),
            wire_bytes: 0,
        };
        while let Some(page) = source.next_page()? {
            source.wire_bytes = source
                .wire_bytes
                .checked_add(super::pages::page_wire_bytes(&page)?)
                .filter(|bytes| *bytes <= MAX_FRIEND_RECOVERY_BYTES as u64)
                .ok_or(FriendRecoveryServiceError::InvalidResponse)?;
        }
        source.cursor = 0;
        source.index = 0;
        let frame = frame(FriendRecoveryKind::SNAPSHOT, snapshot.request_id, &snapshot)
            .map_err(|_| FriendRecoveryServiceError::InvalidResponse)?;
        let bytes = hub_core::codec::encode_wire_frame(&frame)
            .map_err(|_| FriendRecoveryServiceError::InvalidResponse)?
            .len() as u64;
        if bytes
            .checked_add(source.wire_bytes)
            .is_none_or(|total| total > MAX_FRIEND_RECOVERY_BYTES as u64)
        {
            return Err(FriendRecoveryServiceError::InvalidResponse);
        }
        Ok(Self::History {
            snapshot: Box::new(snapshot),
            pages: RecoveryReadPages::lazy(source),
        })
    }
}

struct HistoryPages {
    snapshot: Arc<RecoveryReadSnapshot>,
    operations: Arc<[GovernanceEnvelope]>,
    cursor: usize,
    index: u32,
    limit: usize,
    wire_bytes: u64,
}
impl RecoveryReadPageSource for HistoryPages {
    fn wire_bytes(&self) -> u64 {
        self.wire_bytes
    }
    fn next_page(&mut self) -> Result<Option<RecoveryReadPage>, FriendRecoveryServiceError> {
        if self.cursor == self.operations.len() {
            return Ok(None);
        }
        let mut end = self
            .cursor
            .saturating_add(self.limit)
            .min(self.operations.len());
        let page = loop {
            let operations = self
                .operations
                .get(self.cursor..end)
                .filter(|operations| !operations.is_empty())
                .ok_or(FriendRecoveryServiceError::InvalidResponse)?;
            let complete = end == self.operations.len();
            let page = RecoveryReadPage {
                version: WireVersion::new(),
                request_id: self.snapshot.request_id,
                account_id: self.snapshot.account_id,
                nonce: self.snapshot.nonce,
                commitment: self.snapshot.commitment.clone(),
                page_index: self.index,
                envelopes: ManifestAuthorityPageEnvelopes::new(operations.to_vec())
                    .map_err(|_| FriendRecoveryServiceError::InvalidResponse)?,
                next_cursor: if complete {
                    None
                } else {
                    operations.last().map(|op| op.unsigned.governance_op_id)
                },
                complete,
                ext: Default::default(),
            };
            match encode_canonical_body(&page) {
                Ok(_) => break page,
                Err(CanonicalWireError::BodyTooLarge { .. }) if end > self.cursor + 1 => {
                    end -= 1;
                }
                Err(_) => return Err(FriendRecoveryServiceError::InvalidResponse),
            }
        };
        self.cursor = end;
        self.index = self
            .index
            .checked_add(1)
            .ok_or(FriendRecoveryServiceError::InvalidResponse)?;
        Ok(Some(page))
    }
}
