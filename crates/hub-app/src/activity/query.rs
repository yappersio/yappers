use hub_core::ids::{AccountId, DeliveryId, PacketId};
use hub_store::{PacketActivityCursor, PacketActivityRecord, PacketActivityStoreError};

use super::{
    LocalActivityFact, NetworkActivityError, NetworkActivityItem, NetworkActivityUseCases,
    project_record,
};

pub const MAX_ACTIVITY_QUERY_ITEMS: usize = hub_store::MAX_PACKET_ACTIVITY_PAGE;
pub const MAX_RECENT_ACTIVITY_ITEMS: usize = 50;
/// How many index pages [`NetworkActivityUseCases::recent`] reads when rows are left out.
const MAX_RECENT_PAGES: usize = 4;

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
        let mut items = Vec::with_capacity(limit);
        let mut after = None;
        for _ in 0..MAX_RECENT_PAGES {
            let page = self.history_page(account_id, after, limit)?;
            items.extend(page.items);
            after = page.next_cursor;
            if items.len() >= limit || after.is_none() {
                break;
            }
        }
        items.truncate(limit);
        Ok(items)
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
        let items = project_rows(account_id, &page.records, |record| {
            self.local_fact(account_id, record)
        })?;
        // Past the page's last record, shown or not, so a skipped row never repeats a page.
        let next_cursor =
            page.records.last().filter(|_| page.has_more).map(|last| {
                ActivityQueryCursor::new(account_id, last.created_at_ms, last.delivery_id)
            });
        Ok(ActivityQueryPage { items, next_cursor })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ActivityQueryError {
    #[error("message delivery query exceeds 800 messages")]
    InvalidMessageLimit,
    #[error(transparent)]
    Archive(#[from] hub_store::MessageArchiveStoreError),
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

/// Test round #33: one odd row never fails the page. A row whose receipt does not check out
/// shows without its local details (`Unavailable`, "details unavailable"); a row whose local
/// outbox state contradicts it is left out. Store failures still fail the page. Each row's cause
/// is logged once per run, not on every read.
fn project_rows(
    account_id: AccountId,
    records: &[PacketActivityRecord],
    mut local_fact: impl FnMut(
        &PacketActivityRecord,
    ) -> Result<Option<LocalActivityFact>, NetworkActivityError>,
) -> Result<Vec<NetworkActivityItem>, NetworkActivityError> {
    let mut items = Vec::with_capacity(records.len());
    for record in records {
        // A call's offer and its other controls are the call's own signals: the call list shows
        // the call, and nobody sent anybody a message.
        if hub_core::audio::is_audio_control_content_type(record.content_type.as_str()) {
            continue;
        }
        let fact = match local_fact(record) {
            Ok(fact) => fact,
            Err(
                error @ (NetworkActivityError::InvalidReceiptEvidence
                | NetworkActivityError::ReceiptManifestUnavailable),
            ) => {
                log_row_once(record.packet_id, &error, "shown without its receipt");
                None
            }
            Err(
                error @ (NetworkActivityError::InvalidActivityRecord
                | NetworkActivityError::ConflictingDelivery { .. }
                | NetworkActivityError::InconsistentOutbox),
            ) => {
                log_row_once(record.packet_id, &error, "left out");
                continue;
            }
            Err(error) => return Err(error),
        };
        match project_record(account_id, record, fact) {
            Ok(item) => items.push(item),
            Err(error) => log_row_once(record.packet_id, &error, "left out"),
        }
    }
    Ok(items)
}

/// The rows already logged; cleared when full, so a long run logs a row again at most rarely.
const MAX_LOGGED_ROWS: usize = 1_024;

fn log_row_once(packet_id: PacketId, error: &NetworkActivityError, outcome: &'static str) {
    static LOGGED: std::sync::Mutex<std::collections::BTreeSet<PacketId>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut logged = LOGGED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if logged.len() >= MAX_LOGGED_ROWS {
        logged.clear();
    }
    if logged.insert(packet_id) {
        tracing::warn!(cause = %error, outcome, "activity: an unprojectable row");
    }
}

#[cfg(test)]
mod row_isolation_tests;
