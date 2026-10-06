use hub_core::ids::{AccountId, DeliveryId};
use hub_store::{PacketActivityCursor, PacketActivityStoreError};

use super::{NetworkActivityError, NetworkActivityItem, NetworkActivityUseCases, project_record};

pub const MAX_ACTIVITY_QUERY_ITEMS: usize = hub_store::MAX_PACKET_ACTIVITY_PAGE;
pub const MAX_RECENT_ACTIVITY_ITEMS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActivityQueryCursor {
    account_id: AccountId,
    created_at_ms: u64,
    delivery_id: DeliveryId,
}

impl ActivityQueryCursor {
    #[must_use]
    pub const fn new(account_id: AccountId, created_at_ms: u64, delivery_id: DeliveryId) -> Self {
        Self {
            account_id,
            created_at_ms,
            delivery_id,
        }
    }

    #[must_use]
    pub const fn created_at_ms(self) -> u64 {
        self.created_at_ms
    }

    #[must_use]
    pub const fn delivery_id(self) -> DeliveryId {
        self.delivery_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityQueryPage {
    pub items: Vec<NetworkActivityItem>,
    pub next_cursor: Option<ActivityQueryCursor>,
}

impl NetworkActivityUseCases<'_> {
    pub fn recent(
        &self,
        account_id: AccountId,
        limit: usize,
    ) -> Result<Vec<NetworkActivityItem>, ActivityQueryError> {
        if !(1..=MAX_RECENT_ACTIVITY_ITEMS).contains(&limit) {
            return Err(ActivityQueryError::InvalidRecentLimit);
        }
        Ok(self.history_page(account_id, None, limit)?.items)
    }

    /// One page of the account's local activity index, newest first, each packet joined with
    /// this device's outbox or inbox state (P-ACCOUNT-LOG AL2). It reads one index page and
    /// touches no account view.
    pub fn history_page(
        &self,
        account_id: AccountId,
        after: Option<ActivityQueryCursor>,
        limit: usize,
    ) -> Result<ActivityQueryPage, ActivityQueryError> {
        if !(1..=MAX_ACTIVITY_QUERY_ITEMS).contains(&limit) {
            return Err(ActivityQueryError::InvalidHistoryLimit);
        }
        if after.is_some_and(|cursor| cursor.account_id != account_id) {
            return Err(ActivityQueryError::CursorAccountMismatch);
        }
        let page = self.app.store().packet_activity().page(
            account_id,
            after.map(|cursor| PacketActivityCursor {
                created_at_ms: cursor.created_at_ms,
                delivery_id: cursor.delivery_id,
            }),
            limit,
        )?;
        let items = page
            .records
            .iter()
            .map(|record| {
                let fact = self.local_fact(account_id, record)?;
                project_record(account_id, record, fact)
            })
            .collect::<Result<Vec<_>, NetworkActivityError>>()?;
        let next_cursor = items
            .last()
            .filter(|_| page.has_more)
            .map(|last| ActivityQueryCursor::new(account_id, last.created_at_ms, last.delivery_id));
        Ok(ActivityQueryPage { items, next_cursor })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ActivityQueryError {
    #[error("recent activity limit is outside 1..=50")]
    InvalidRecentLimit,
    #[error("activity history limit is outside 1..=100")]
    InvalidHistoryLimit,
    #[error("activity cursor belongs to another account")]
    CursorAccountMismatch,
    #[error(transparent)]
    Store(#[from] PacketActivityStoreError),
    #[error(transparent)]
    Projection(Box<NetworkActivityError>),
}

impl From<NetworkActivityError> for ActivityQueryError {
    fn from(error: NetworkActivityError) -> Self {
        Self::Projection(Box::new(error))
    }
}
