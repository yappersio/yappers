//! Incremental friend-history response pages retain the existing served-page checks.
use super::FriendRecoveryServiceError;
use hub_core::{
    friend_recovery::{RecoveryReadPage, RecoveryReadSnapshot},
    ids::{AccountId, GovernanceOpId},
    manifest_authority::ManifestAuthorityCommitment,
};
use std::collections::VecDeque;

/// Builds the pages of one recovery read one at a time, as the server writes
/// the response, so a server never holds every page of a closure at once.
pub trait RecoveryReadPageSource: Send {
    /// The framed bytes of every page this source yields, together. The
    /// response's write deadline is planned from it, and a page past it fails
    /// the response.
    fn wire_bytes(&self) -> u64;

    /// The next page; `None` once the complete page was taken.
    fn next_page(&mut self) -> Result<Option<RecoveryReadPage>, FriendRecoveryServiceError>;
}

/// The pages of one recovery read response, taken one at a time as the
/// response is written.
pub struct RecoveryReadPages(Box<dyn RecoveryReadPageSource>);

impl RecoveryReadPages {
    /// The pages `source` builds as they are written.
    #[must_use]
    pub fn lazy(source: impl RecoveryReadPageSource + 'static) -> Self {
        Self(Box::new(source))
    }

    /// Pages built already.
    pub fn from_pages(pages: Vec<RecoveryReadPage>) -> Result<Self, FriendRecoveryServiceError> {
        let wire_bytes = pages.iter().try_fold(0_u64, |total, page| {
            total
                .checked_add(page_wire_bytes(page)?)
                .ok_or(FriendRecoveryServiceError::InvalidResponse)
        })?;
        Ok(Self::lazy(BuiltRecoveryPages {
            pages: pages.into(),
            wire_bytes,
        }))
    }

    /// The framed bytes of every page together.
    #[must_use]
    pub fn wire_bytes(&self) -> u64 {
        self.0.wire_bytes()
    }

    /// The next page; `None` once the complete page was taken.
    pub fn next_page(&mut self) -> Result<Option<RecoveryReadPage>, FriendRecoveryServiceError> {
        self.0.next_page()
    }
}

struct BuiltRecoveryPages {
    pages: VecDeque<RecoveryReadPage>,
    wire_bytes: u64,
}

impl RecoveryReadPageSource for BuiltRecoveryPages {
    fn wire_bytes(&self) -> u64 {
        self.wire_bytes
    }

    fn next_page(&mut self) -> Result<Option<RecoveryReadPage>, FriendRecoveryServiceError> {
        Ok(self.pages.pop_front())
    }
}

/// Complete current Hub-frame bytes for one history page.
pub(super) fn page_wire_bytes(page: &RecoveryReadPage) -> Result<u64, FriendRecoveryServiceError> {
    let frame = super::frame(
        hub_core::friend_recovery::FriendRecoveryKind::PAGE,
        page.request_id,
        page,
    )
    .map_err(|_| FriendRecoveryServiceError::InvalidResponse)?;
    let bytes = hub_core::codec::encode_wire_frame(&frame)
        .map_err(|_| FriendRecoveryServiceError::InvalidResponse)?;
    u64::try_from(bytes.len()).map_err(|_| FriendRecoveryServiceError::InvalidResponse)
}

/// A server's checks of the pages it writes for one snapshot, one page at a
/// time: the snapshot's request, account, nonce and commitment, consecutive
/// indexes, operations strictly increasing within the committed count, a
/// cursor naming each partial page's last operation, one complete page last,
/// and no more framed bytes than the source declared. Root signatures were
/// checked when the closure was stored, and the reading client checks them
/// again; a server does not verify them once per read.
pub(super) struct ServedRecoveryPages {
    request_id: [u8; 16],
    account_id: AccountId,
    nonce: [u8; 32],
    commitment: ManifestAuthorityCommitment,
    next_page: u32,
    last: Option<GovernanceOpId>,
    operations: usize,
    complete: bool,
    declared_bytes: u64,
    written_bytes: u64,
}

impl ServedRecoveryPages {
    /// Captures one immutable selection and the source's complete wire allowance.
    pub(super) fn new(snapshot: &RecoveryReadSnapshot, declared_bytes: u64) -> Self {
        Self {
            request_id: snapshot.request_id,
            account_id: snapshot.account_id,
            nonce: snapshot.nonce,
            commitment: snapshot.commitment.clone(),
            next_page: 0,
            last: None,
            operations: 0,
            complete: false,
            declared_bytes,
            written_bytes: 0,
        }
    }

    /// Checks `page`, framed to `page_bytes`, as the next page written.
    pub(super) fn accept(
        &mut self,
        page: &RecoveryReadPage,
        page_bytes: u64,
    ) -> Result<(), FriendRecoveryServiceError> {
        page.validate_shape()
            .map_err(|_| FriendRecoveryServiceError::InvalidResponse)?;
        if self.complete
            || page.page_index != self.next_page
            || page.request_id != self.request_id
            || page.account_id != self.account_id
            || page.nonce != self.nonce
            || page.commitment != self.commitment
        {
            return Err(FriendRecoveryServiceError::InvalidResponse);
        }
        for operation in page.envelopes.as_slice() {
            let id = operation.unsigned.governance_op_id;
            if self.last.is_some_and(|last| last >= id) {
                return Err(FriendRecoveryServiceError::InvalidResponse);
            }
            self.last = Some(id);
            self.operations = self
                .operations
                .checked_add(1)
                .ok_or(FriendRecoveryServiceError::InvalidResponse)?;
        }
        let cursor = (!page.complete).then_some(self.last).flatten();
        if self.operations > self.commitment.operation_count as usize || page.next_cursor != cursor
        {
            return Err(FriendRecoveryServiceError::InvalidResponse);
        }
        self.written_bytes = self
            .written_bytes
            .checked_add(page_bytes)
            .filter(|written| *written <= self.declared_bytes)
            .ok_or(FriendRecoveryServiceError::InvalidResponse)?;
        self.next_page = self
            .next_page
            .checked_add(1)
            .ok_or(FriendRecoveryServiceError::InvalidResponse)?;
        self.complete = page.complete;
        Ok(())
    }

    /// Whether the last page written was the complete one.
    pub(super) fn finish(&self) -> Result<(), FriendRecoveryServiceError> {
        if self.complete {
            Ok(())
        } else {
            Err(FriendRecoveryServiceError::InvalidResponse)
        }
    }
}
