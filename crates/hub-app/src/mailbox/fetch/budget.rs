//! Conservative complete-wire accounting includes unsuccessful partial exchanges.

use super::FetchError;
use hub_core::{codec::encode_canonical_body, frame::FRAME_HEADER_LEN, mailbox::ops::MailboxFrame};

/// Maximum inspected pending entries in one phone opportunity.
pub const MAX_FETCH_ITEMS: usize = 64;
/// Maximum charged application wire bytes in one phone opportunity.
pub const MAX_FETCH_BYTES: usize = 1024 * 1024;
/// Maximum total elapsed opportunity time, including receive commits.
pub const MAX_FETCH_TIME: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) struct Budget {
    pub(super) bytes: usize,
    pub(super) items: usize,
    seen: std::collections::BTreeSet<(
        hub_core::mailbox::ids::StoreId,
        hub_core::mailbox::ids::CopyId,
    )>,
}
impl Budget {
    pub(super) fn exhausted() -> Self {
        Self {
            bytes: 0,
            items: 0,
            seen: Default::default(),
        }
    }
    pub(super) fn new() -> Self {
        Self {
            bytes: MAX_FETCH_BYTES,
            items: MAX_FETCH_ITEMS,
            seen: Default::default(),
        }
    }
    pub(super) fn reserve(
        &mut self,
        frame: &MailboxFrame,
        response: usize,
    ) -> Result<usize, FetchError> {
        let request = encode_canonical_body(frame)?
            .len()
            .checked_add(FRAME_HEADER_LEN)
            .ok_or(FetchError::Budget)?;
        let total = request.checked_add(response).ok_or(FetchError::Budget)?;
        self.bytes = self.bytes.checked_sub(total).ok_or(FetchError::Budget)?;
        Ok(response)
    }
    pub(super) fn complete(&mut self, reserved: usize, actual: usize) -> Result<(), FetchError> {
        let unused = reserved.checked_sub(actual).ok_or(FetchError::Protocol)?;
        self.bytes = self
            .bytes
            .checked_add(unused)
            .filter(|value| *value <= MAX_FETCH_BYTES)
            .ok_or(FetchError::Protocol)?;
        Ok(())
    }
    pub(super) fn see(
        &mut self,
        store: hub_core::mailbox::ids::StoreId,
        id: hub_core::mailbox::ids::CopyId,
    ) -> bool {
        if self.seen.contains(&(store, id)) {
            return true;
        }
        if self.items == 0 {
            return false;
        }
        self.items -= 1;
        self.seen.insert((store, id));
        true
    }
}
