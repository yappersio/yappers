//! Disposable cursors advance bounded pool cleanup before the account accepts more work.
use super::fetch::FetchError;
use hub_core::ids::AccountId;
use hub_store::mailbox::{
    MailboxResult, MailboxScanCursor,
    inbox_state::ReceiveCleanupCursor,
    quarantine::{EvidenceCleanupCursor, EvidencePool},
};
use std::sync::Arc;
use tokio::time::{Instant, timeout_at};

#[derive(Default)]
pub(crate) struct Maintenance {
    receive: ReceiveCleanupCursor,
    records: hub_store::mailbox::restore::RecordCleanupCursor,
    evidence: [Option<EvidenceCleanupCursor>; 3],
    receipts: Option<MailboxScanCursor>,
    requests: hub_store::mailbox::requests::RequestCleanupCursor,
}
impl Maintenance {
    pub(crate) fn turn(
        &mut self,
        store: &hub_store::Store,
        account: AccountId,
        now: u64,
    ) -> MailboxResult<(usize, bool)> {
        let repo = store.mailbox();
        let mut receive = repo.cleanup_receive(account, now, self.receive.clone())?;
        if receive.scanned == 0
            && let Some(next) = receive.next.take()
        {
            receive = repo.cleanup_receive(account, now, next)?;
        }
        let mut more = receive.next.is_some();
        self.receive = receive.next.unwrap_or_default();
        let mut issues = receive.issues.len();
        for (cursor, pool) in self.evidence.iter_mut().zip([
            EvidencePool::Contact,
            EvidencePool::Requests,
            EvidencePool::Fetch,
        ]) {
            let page = repo.cleanup_receive_evidence(account, pool, now, cursor.as_ref())?;
            more |= page.next.is_some();
            *cursor = page.next;
            issues += page.issues;
        }
        let receipts = repo.cleanup_receipt_intents(account, now, self.receipts.as_ref())?;
        more |= receipts.after.is_some();
        self.receipts = receipts.after;
        issues += receipts.issues.len();
        let mut requests = repo.cleanup_request_events(account, now, self.requests.clone())?;
        if requests.scanned == 0
            && let Some(next) = requests.next.take()
        {
            requests = repo.cleanup_request_events(account, now, next)?;
        }
        more |= requests.next.is_some();
        self.requests = requests.next.unwrap_or_default();
        issues += requests.issues;
        let records = repo.cleanup_record_downloads(account, now, self.records.clone())?;
        more |= records.next.is_some();
        self.records = records.next.unwrap_or_default();
        issues += records.issues;
        let sends = repo.retire_sends(account, now)?;
        issues += sends.issues;
        // Review H2: a mini app update still waiting for its instance past its TTL goes
        // here, at start and on every retention turn, not only when the instance is touched.
        if let Err(error) = store.webxdc_state().sweep_expired_pending(account, now) {
            tracing::debug!(%error, "mini app waiting updates could not be swept");
            issues += 1;
        }
        more |= sends.scanned == 64;
        Ok((issues, more))
    }
}

/// The existing retry worker shares retention progress with receive, even on send-only accounts.
pub(crate) async fn run(
    app: &crate::HubApp,
    account: AccountId,
    until: Instant,
) -> Result<bool, FetchError> {
    let resources = app.mailbox_resources.get(account)?;
    let permit = timeout_at(until, Arc::clone(&resources.setup).acquire_owned())
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| FetchError::Poisoned)?;
    let now = app
        .message_clock()
        .now_ms(hub_core::time::unix_now_ms_saturating());
    let store = app.shared_store();
    let (issues, more) = timeout_at(
        until,
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            resources
                .maintenance
                .lock()
                .map_err(|_| hub_store::mailbox::MailboxError::StateChanged)?
                .turn(&store, account, now)
        }),
    )
    .await
    .map_err(|_| FetchError::Deadline)?
    .map_err(|_| FetchError::Poisoned)??;
    if issues > 0 {
        tracing::debug!(issues, "mailbox retention isolated unusable rows");
    }
    Ok(more)
}
