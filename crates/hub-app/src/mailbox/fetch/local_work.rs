//! Local replay reserves the same remaining allowance before touching retained bytes (I29).
use super::*;

pub(crate) struct LocalWork {
    items: usize,
    bytes: usize,
    lease: FetchLease,
}
impl LocalWork {
    pub(crate) fn limits(&self) -> (usize, usize) {
        (self.items, self.bytes)
    }
}
impl FetchOpportunity {
    pub(crate) fn reserve_replay_page(
        &mut self,
        account: AccountId,
    ) -> hub_store::mailbox::MailboxResult<LocalWork> {
        use hub_store::mailbox::{MailboxError, MailboxPool};
        if self.account() != account || tokio::time::Instant::now() >= self.deadline {
            return Err(MailboxError::StateChanged);
        }
        if self.remaining() != (MAX_FETCH_ITEMS, MAX_FETCH_BYTES) {
            return Err(MailboxError::Capacity(MailboxPool::Fetch));
        }
        self.reserve_local().map_err(|_| MailboxError::StateChanged)
    }
    pub(crate) fn remaining(&self) -> (usize, usize) {
        (self.budget.items, self.budget.bytes)
    }
    pub(crate) fn reserve_local(&mut self) -> Result<LocalWork, FetchError> {
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        if self.budget.items == 0 || self.budget.bytes == 0 {
            return Err(FetchError::Budget);
        }
        let work = LocalWork {
            items: self.budget.items,
            bytes: self.budget.bytes,
            lease: self.lease(),
        };
        self.budget.items = 0;
        self.budget.bytes = 0;
        Ok(work)
    }
    pub(crate) fn settle_local(
        &mut self,
        work: LocalWork,
        items: usize,
        bytes: usize,
    ) -> Result<(), FetchError> {
        if !Arc::ptr_eq(&self.lease.0, &work.lease.0) {
            return Err(FetchError::Identity);
        }
        let unused_items = work.items.checked_sub(items).ok_or(FetchError::Protocol)?;
        let unused_bytes = work.bytes.checked_sub(bytes).ok_or(FetchError::Protocol)?;
        let items = self
            .budget
            .items
            .checked_add(unused_items)
            .filter(|items| *items <= MAX_FETCH_ITEMS)
            .ok_or(FetchError::Protocol)?;
        let bytes = self
            .budget
            .bytes
            .checked_add(unused_bytes)
            .filter(|bytes| *bytes <= MAX_FETCH_BYTES)
            .ok_or(FetchError::Protocol)?;
        self.budget.items = items;
        self.budget.bytes = bytes;
        Ok(())
    }
}
