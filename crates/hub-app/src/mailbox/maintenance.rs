//! Disposable cursors advance bounded pool cleanup before the account accepts more work.
use super::fetch::FetchError;
use hub_core::ids::AccountId;
use hub_store::mailbox::{
    MailboxResult, MailboxScanCursor,
    inbox_state::ReceiveCleanupCursor,
    quarantine::{EvidenceCleanupCursor, EvidencePool},
    send_intent::SendRetirementCursor,
};
use std::sync::Arc;
use tokio::time::{Instant, timeout_at};

/// How long a sweep of more than [`SHORT_SWEEP_TURNS`] is followed by none. Rows leave by a
/// deadline days away, and a large store pays several durable writes per turn.
const REST_MS: u64 = 60 * 1000;
/// A sweep this short costs little, and gives consumed staging back at once.
const SHORT_SWEEP_TURNS: u32 = 3;

/// One table's place in the running sweep.
#[derive(Default)]
enum Scan<C> {
    #[default]
    Start,
    At(C),
    /// Read to its end; waits for the others. Starting over at once would leave the sweep
    /// without an end: tables of 5, 7 and 4 pages end on the same turn only after 140.
    Done,
}
impl<C> Scan<C> {
    fn due(&self) -> bool {
        !matches!(self, Self::Done)
    }
    fn cursor(&self) -> Option<&C> {
        match self {
            Self::At(cursor) => Some(cursor),
            Self::Start | Self::Done => None,
        }
    }
    fn advance(&mut self, next: Option<C>) {
        *self = next.map_or(Self::Done, Self::At);
    }
}

#[derive(Default)]
struct Sweep {
    turns: u32,
    receive: Scan<ReceiveCleanupCursor>,
    records: Scan<hub_store::mailbox::restore::RecordCleanupCursor>,
    evidence: [Scan<EvidenceCleanupCursor>; 3],
    receipts: Scan<MailboxScanCursor>,
    requests: Scan<hub_store::mailbox::requests::RequestCleanupCursor>,
    sends: Scan<SendRetirementCursor>,
}
impl Sweep {
    fn more(&self) -> bool {
        self.receive.due()
            || self.records.due()
            || self.evidence.iter().any(Scan::due)
            || self.receipts.due()
            || self.requests.due()
            || self.sends.due()
    }
}

#[derive(Default)]
pub(crate) struct Maintenance {
    sweep: Sweep,
    /// When the last long sweep ended.
    ended_ms: Option<u64>,
}
impl Maintenance {
    /// Reads one page of each table the running sweep has not finished. Returns the unusable
    /// rows met and whether the sweep goes on.
    pub(crate) fn turn(
        &mut self,
        store: &hub_store::Store,
        account: AccountId,
        now: u64,
    ) -> MailboxResult<(usize, bool)> {
        // A clock set back never prolongs the rest.
        if self
            .ended_ms
            .is_some_and(|ended| (ended..ended.saturating_add(REST_MS)).contains(&now))
        {
            return Ok((0, false));
        }
        self.ended_ms = None;
        let repo = store.mailbox();
        let sweep = &mut self.sweep;
        sweep.turns = sweep.turns.saturating_add(1);
        let mut issues = 0;
        if sweep.receive.due() {
            let cursor = sweep.receive.cursor().cloned().unwrap_or_default();
            let mut receive = repo.cleanup_receive(account, now, cursor)?;
            if receive.scanned == 0
                && let Some(next) = receive.next.take()
            {
                receive = repo.cleanup_receive(account, now, next)?;
            }
            sweep.receive.advance(receive.next);
            issues += receive.issues.len();
        }
        for (scan, pool) in sweep.evidence.iter_mut().zip([
            EvidencePool::Contact,
            EvidencePool::Requests,
            EvidencePool::Fetch,
        ]) {
            if scan.due() {
                let page = repo.cleanup_receive_evidence(account, pool, now, scan.cursor())?;
                scan.advance(page.next);
                issues += page.issues;
            }
        }
        if sweep.receipts.due() {
            let receipts = repo.cleanup_receipt_intents(account, now, sweep.receipts.cursor())?;
            sweep.receipts.advance(receipts.after);
            issues += receipts.issues.len();
        }
        if sweep.requests.due() {
            let cursor = sweep.requests.cursor().cloned().unwrap_or_default();
            let mut requests = repo.cleanup_request_events(account, now, cursor)?;
            if requests.scanned == 0
                && let Some(next) = requests.next.take()
            {
                requests = repo.cleanup_request_events(account, now, next)?;
            }
            sweep.requests.advance(requests.next);
            issues += requests.issues;
        }
        if sweep.records.due() {
            let cursor = sweep.records.cursor().cloned().unwrap_or_default();
            let records = repo.cleanup_record_downloads(account, now, cursor)?;
            sweep.records.advance(records.next);
            issues += records.issues;
        }
        if sweep.sends.due() {
            let sends = repo.retire_sends(account, now, sweep.sends.cursor())?;
            sweep.sends.advance(sends.next);
            issues += sends.issues;
        }
        // Review H2: a mini app update still waiting for its instance past its TTL goes
        // here, at start and on every retention sweep, not only when the instance is touched.
        if sweep.turns == 1
            && let Err(error) = store.webxdc_state().sweep_expired_pending(account, now)
        {
            tracing::debug!(%error, "mini app waiting updates could not be swept");
            issues += 1;
        }
        let more = sweep.more();
        if !more {
            self.ended_ms = (sweep.turns > SHORT_SWEEP_TURNS).then_some(now);
            self.sweep = Sweep::default();
        }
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

#[cfg(test)]
#[path = "maintenance/tests.rs"]
mod tests;
