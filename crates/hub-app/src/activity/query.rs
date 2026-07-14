use hub_core::{
    ids::{AccountId, DeliveryId},
    view::ActivityView,
};
use hub_viewbase::DecodedDomainBody;

use crate::account_view_publication::prepare_rebuilt_account_view;

use super::{NetworkActivityError, NetworkActivityItem, NetworkActivityUseCases, project_views};

pub const MAX_ACTIVITY_QUERY_ITEMS: usize = 100;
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
        let prepared = prepare_rebuilt_account_view(self.app.store(), account_id)?;
        let views = full_activity_views(&prepared.base);
        let items = project_views(account_id, &views, |view| self.local_fact(account_id, view))?;
        Ok(paginate(account_id, items, after, limit))
    }
}

fn full_activity_views(reduction: &hub_viewbase::AccountReduction) -> Vec<ActivityView> {
    let account_id = reduction.snapshot().id_body.account_id;
    reduction
        .domain()
        .decoded
        .iter()
        .filter_map(|decoded| {
            let DecodedDomainBody::PacketActivity(activity) = decoded.body() else {
                return None;
            };
            if activity.peer_account == account_id {
                return None;
            }
            let operation = decoded.operation();
            let body = &operation.unsigned.id_body;
            Some(ActivityView {
                operation_id: operation.unsigned.operation_id,
                author_device_id: body.author_device_id,
                author_device_generation: body.author_device_generation,
                source_seq: body.source_seq,
                created_at_ms: body.created_at_ms,
                activity: activity.clone(),
            })
        })
        .collect()
}

fn paginate(
    account_id: AccountId,
    items: Vec<NetworkActivityItem>,
    after: Option<ActivityQueryCursor>,
    limit: usize,
) -> ActivityQueryPage {
    let mut filtered = items
        .into_iter()
        .filter(|item| after.is_none_or(|cursor| item_is_after(item, cursor)))
        .take(limit + 1)
        .collect::<Vec<_>>();
    let has_more = filtered.len() > limit;
    if has_more {
        filtered.pop();
    }
    let next_cursor = has_more.then(|| {
        let last = filtered.last().expect("non-empty full activity page");
        ActivityQueryCursor::new(account_id, last.created_at_ms, last.delivery_id)
    });
    ActivityQueryPage {
        items: filtered,
        next_cursor,
    }
}

fn item_is_after(item: &NetworkActivityItem, cursor: ActivityQueryCursor) -> bool {
    item.created_at_ms < cursor.created_at_ms
        || (item.created_at_ms == cursor.created_at_ms && item.delivery_id > cursor.delivery_id)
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
    Rebuild(Box<crate::AccountViewPublicationError>),
    #[error(transparent)]
    Projection(Box<NetworkActivityError>),
}

impl From<crate::AccountViewPublicationError> for ActivityQueryError {
    fn from(error: crate::AccountViewPublicationError) -> Self {
        Self::Rebuild(Box::new(error))
    }
}

impl From<NetworkActivityError> for ActivityQueryError {
    fn from(error: NetworkActivityError) -> Self {
        Self::Projection(Box::new(error))
    }
}

#[cfg(test)]
mod tests;
