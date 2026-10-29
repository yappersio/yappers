//! Explicit finite quarantine re-evaluation shares the existing account fetch lease and receive path.
use super::*;
use crate::mailbox::fetch::{FetchCoordinator, FetchError, MAX_FETCH_BYTES, MAX_FETCH_ITEMS};
use hub_store::mailbox::quarantine::QuarantineScanIssue;

/// A finite local retry stop; no outcome starts a timer or contacts a store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuarantineRetryStop {
    /// The current bounded sweep reached its end.
    Idle,
    /// The64-row scan allowance ended.
    Items,
    /// The one-MiB encoded local value allowance ended.
    Bytes,
    /// The shared ten-second deadline ended; admitted blocking work retains its lease.
    Deadline,
    /// Local durable capacity paused remaining re-evaluation.
    Capacity,
}
/// Scoped item failure; exact encrypted evidence remains available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuarantineRetryIssue {
    /// Current keys/authority or a local CAS are not ready.
    Deferred,
    /// Future local or signed semantics remain retained without rights.
    Unsupported,
    /// One malformed/misbound item was isolated.
    Invalid,
    /// One corrupt local value cannot fit a finite retry scan.
    TooLarge,
}
/// Counts describe local work, never application delivery or a remotely submitted ACK.
pub struct QuarantineRetryReport {
    /// Rows inspected, including retained unsupported and not-due rows.
    pub scanned: usize,
    /// Complete encoded local values inspected, at most one MiB.
    pub bytes: usize,
    /// Claimed items passed through the existing authenticated receive pipeline.
    pub reevaluated: usize,
    /// Bounded per-row issues, retaining all unavailable evidence.
    pub issues: Vec<QuarantineRetryIssue>,
    /// A later explicit lifecycle opportunity can continue or retry work.
    pub more: bool,
    /// Finite reason this opportunity ended.
    pub stop: QuarantineRetryStop,
}
impl RepositoryFetchReceiver {
    /// Re-evaluates one finite local page after foreground, committed key/control
    /// changes, or a format upgrade. Uses the same account coordinator as network
    /// fetch, so neither path overlaps the other or detaches uncharged crypto.
    pub async fn retry_quarantine(
        &mut self,
        coordinator: &FetchCoordinator,
        trigger: QuarantineTrigger,
    ) -> Result<QuarantineRetryReport, FetchError> {
        if coordinator.account() != self.account {
            return Err(FetchError::Identity);
        }
        let opportunity = coordinator.begin()?;
        let deadline = opportunity.deadline();
        let lease = opportunity.lease();
        let now =
            (self.clock)().ok_or(MailboxError::InvalidInput("quarantine clock unavailable"))?;
        let after = self.quarantine_after.clone();
        let mut report = QuarantineRetryReport {
            scanned: 0,
            bytes: 0,
            reevaluated: 0,
            issues: Vec::new(),
            more: false,
            stop: QuarantineRetryStop::Idle,
        };
        let page = match tokio::time::timeout_at(
            deadline,
            self.blocking(lease.clone(), move |store, account| {
                store.mailbox().claim_quarantine_page(
                    account,
                    now,
                    after.as_ref(),
                    trigger,
                    MAX_FETCH_ITEMS,
                    MAX_FETCH_BYTES,
                )
            }),
        )
        .await
        {
            Err(_) => {
                report.stop = QuarantineRetryStop::Deadline;
                report.more = true;
                return Ok(report);
            }
            Ok(result) => result?,
        };
        report.scanned = page.scanned;
        report.bytes = page.bytes;
        report.more = page.more;
        report.issues = page
            .issues
            .into_iter()
            .map(|issue| match issue {
                QuarantineScanIssue::Unsupported => QuarantineRetryIssue::Unsupported,
                QuarantineScanIssue::Invalid => QuarantineRetryIssue::Invalid,
                QuarantineScanIssue::TooLarge => QuarantineRetryIssue::TooLarge,
            })
            .collect();
        self.quarantine_after = page.next;
        if page.more {
            report.stop = if page.scanned >= MAX_FETCH_ITEMS {
                QuarantineRetryStop::Items
            } else {
                QuarantineRetryStop::Bytes
            };
        }
        for row in page.rows {
            if tokio::time::Instant::now() >= deadline {
                report.stop = QuarantineRetryStop::Deadline;
                report.more = true;
                break;
            }
            let result = tokio::time::timeout_at(
                deadline,
                self.receive_observed(row.store, row.copy, lease.clone(), Some(row.created_at_ms)),
            )
            .await;
            match result {
                Err(_) => {
                    report.stop = QuarantineRetryStop::Deadline;
                    report.more = true;
                    break;
                }
                Ok(Ok(())) => report.reevaluated += 1,
                Ok(Err(MailboxError::Capacity(_))) => {
                    report.stop = QuarantineRetryStop::Capacity;
                    report.more = true;
                    break;
                }
                Ok(Err(error @ MailboxError::Store(_))) => return Err(error.into()),
                Ok(Err(error)) => report.issues.push(issue(&error)),
            }
        }
        Ok(report)
    }
}
fn issue(error: &MailboxError) -> QuarantineRetryIssue {
    match error {
        MailboxError::Unsupported(_)
        | MailboxError::Canonical(hub_core::codec::CanonicalWireError::Unknown(_)) => {
            QuarantineRetryIssue::Unsupported
        }
        MailboxError::PendingAuthority
        | MailboxError::StateChanged
        | MailboxError::NotFound
        | MailboxError::Crypto(hub_crypto::CryptoError::RecipientSlotNotFound) => {
            QuarantineRetryIssue::Deferred
        }
        _ => QuarantineRetryIssue::Invalid,
    }
}

#[cfg(test)]
mod tests;
