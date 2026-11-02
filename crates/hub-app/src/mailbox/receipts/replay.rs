//! One explicit higher-format receipt replay turn owns its lease through blocking completion.

use super::super::fetch::{FetchLease, FetchOpportunity};
use hub_core::{codec::CanonicalWireError, ids::AccountId};
use hub_crypto::DeviceKeyBundle;
use hub_store::mailbox::{
    MailboxError, MailboxResult, MailboxScanCursor, receipt_intent::ReceiptScanIssue,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Semaphore;

struct Lease {
    active: Arc<AtomicBool>,
    _account: FetchLease,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

/// One retained receipt remains untouched or has no supported semantic effect this turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptReplayIssue {
    /// Future metadata or entries are retained at this format without new permissions.
    Unsupported,
    /// Current local/peer authority, contact state or exact-row CAS changed.
    Deferred,
    /// Malformed or misbound evidence requires scoped repair.
    Invalid,
    /// An oversized stored value was skipped without copying its body.
    TooLarge,
}
/// Bounded observations from one explicit startup/foreground trigger.
pub struct ReceiptReplayReport {
    /// All inspected evidence rows, at most 64.
    pub scanned: usize,
    /// Encoded bytes admitted to decoding, at most one MiB.
    pub bytes: usize,
    /// Understood exact receipt entries applied through the shared send reducer.
    pub applied: usize,
    /// Evidence rows fully understood and atomically removed after semantic commit.
    pub settled: usize,
    /// Evidence rows still containing future entries, retained with their signatures.
    pub retained: usize,
    /// At most one scoped issue per inspected evidence row.
    pub issues: Vec<ReceiptReplayIssue>,
    /// Another explicit opportunity can continue the saved bounded cursor.
    pub more: bool,
}

/// Shared per-account replay ownership; construction starts no timer or network work.
#[derive(Clone)]
pub struct ReceiptReplayCoordinator {
    account: AccountId,
    active: Arc<AtomicBool>,
    cursor: Arc<Mutex<Option<MailboxScanCursor>>>,
    cpu: Arc<Semaphore>,
}
impl ReceiptReplayCoordinator {
    /// Creates a finite replay lane shared by its clones.
    pub fn new(account: AccountId) -> Self {
        Self {
            account,
            active: Arc::new(AtomicBool::new(false)),
            cursor: Arc::new(Mutex::new(None)),
            cpu: Arc::new(Semaphore::new(1)),
        }
    }

    /// Claims and completes one bounded page in the same admitted blocking job.
    /// Cancelling its waiter never releases the lane or strands claimed-but-unprocessed work.
    pub async fn opportunity(
        &self,
        app: Arc<crate::HubApp>,
        device: Arc<DeviceKeyBundle>,
        opportunity: &mut FetchOpportunity,
    ) -> MailboxResult<ReceiptReplayReport> {
        let reservation = opportunity.reserve_replay_page(self.account)?;
        let report = tokio::time::timeout_at(
            opportunity.deadline(),
            self.run(app, device, opportunity.lease()),
        )
        .await
        .map_err(|_| MailboxError::StateChanged)??;
        opportunity
            .settle_local(reservation, report.scanned, report.bytes)
            .map_err(|_| MailboxError::Integrity("receipt replay allowance"))?;
        Ok(report)
    }
    async fn run(
        &self,
        app: Arc<crate::HubApp>,
        device: Arc<DeviceKeyBundle>,
        account_lease: FetchLease,
    ) -> MailboxResult<ReceiptReplayReport> {
        let cursor = Arc::clone(&self.cursor);
        let account = self.account;
        self.blocking(app, account_lease, move |app| {
            let identity = app
                .store()
                .local_identity()?
                .ok_or(MailboxError::PendingAuthority)?;
            if identity.account_id() != account
                || identity.device_id() != device.device_id()
                || identity.device_generation() != device.generation()
            {
                return Err(MailboxError::StateChanged);
            }
            let after = cursor
                .lock()
                .map_err(|_| MailboxError::StateChanged)?
                .clone();
            let page = app
                .store()
                .mailbox()
                .claim_receipt_evidence(account, after.as_ref())?;
            let mut report = ReceiptReplayReport {
                scanned: page.scanned,
                bytes: page.bytes,
                applied: 0,
                settled: 0,
                retained: 0,
                more: page.after.is_some(),
                issues: page
                    .issues
                    .into_iter()
                    .map(|issue| match issue {
                        ReceiptScanIssue::Unsupported => ReceiptReplayIssue::Unsupported,
                        ReceiptScanIssue::Invalid => ReceiptReplayIssue::Invalid,
                        ReceiptScanIssue::TooLarge => ReceiptReplayIssue::TooLarge,
                    })
                    .collect(),
            };
            for claim in page.entries {
                let peer = claim.row().peer;
                let result = app
                    .store()
                    .mailbox()
                    .prepare_receipt_replay(claim, &device)
                    .and_then(|prepared| app.store().mailbox().commit_receipt_replay(prepared));
                match result {
                    Ok(outcome) => {
                        report.applied += outcome.applied;
                        if outcome.retained_unknown {
                            report.retained += 1;
                            report.issues.push(ReceiptReplayIssue::Unsupported);
                        } else {
                            report.settled += 1;
                        }
                        if outcome.applied > 0 {
                            super::super::parked::notify(app, account, Some(peer), None);
                        }
                    }
                    Err(error @ MailboxError::Store(_)) => return Err(error),
                    Err(error) => report.issues.push(issue(&error)),
                }
            }
            *cursor.lock().map_err(|_| MailboxError::StateChanged)? = page.after;
            Ok(report)
        })
        .await
    }

    async fn blocking<T: Send + 'static>(
        &self,
        app: Arc<crate::HubApp>,
        account_lease: FetchLease,
        work: impl FnOnce(&crate::HubApp) -> MailboxResult<T> + Send + 'static,
    ) -> MailboxResult<T> {
        self.active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| MailboxError::StateChanged)?;
        let lease = Lease {
            active: Arc::clone(&self.active),
            _account: account_lease,
        };
        let permit = Arc::clone(&self.cpu)
            .acquire_owned()
            .await
            .map_err(|_| MailboxError::StateChanged)?;
        tokio::task::spawn_blocking(move || {
            let (_lease, _permit) = (lease, permit);
            work(&app)
        })
        .await
        .map_err(|_| MailboxError::StateChanged)?
    }
}

fn issue(error: &MailboxError) -> ReceiptReplayIssue {
    match error {
        MailboxError::Unsupported(_)
        | MailboxError::Canonical(CanonicalWireError::Unknown(_))
        | MailboxError::Crypto(hub_crypto::CryptoError::UnsupportedMailboxBody) => {
            ReceiptReplayIssue::Unsupported
        }
        MailboxError::StateChanged | MailboxError::PendingAuthority | MailboxError::NotFound => {
            ReceiptReplayIssue::Deferred
        }
        _ => ReceiptReplayIssue::Invalid,
    }
}

#[cfg(test)]
mod tests;
