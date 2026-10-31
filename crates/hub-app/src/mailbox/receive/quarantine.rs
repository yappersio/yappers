//! Explicit finite quarantine re-evaluation shares the existing account fetch lease and receive path.
use super::*;
#[cfg(test)]
use crate::mailbox::fetch::MAX_FETCH_BYTES;
use crate::mailbox::fetch::{FetchCoordinator, FetchError, FetchOpportunity};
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
    /// Earliest retained local retry found by this bounded sweep.
    pub next_retry_ms: Option<u64>,
}

#[derive(Default)]
pub(super) struct RetryCursors {
    due: Option<hub_store::mailbox::quarantine::QuarantineCursor>,
    keys: Option<hub_store::mailbox::quarantine::QuarantineCursor>,
    format: Option<hub_store::mailbox::quarantine::QuarantineCursor>,
}
impl RetryCursors {
    fn cursor(
        &mut self,
        trigger: QuarantineTrigger,
    ) -> &mut Option<hub_store::mailbox::quarantine::QuarantineCursor> {
        match trigger {
            QuarantineTrigger::Due => &mut self.due,
            QuarantineTrigger::KeysChanged => &mut self.keys,
            QuarantineTrigger::FormatChanged => &mut self.format,
        }
    }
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
        let mut opportunity = coordinator.begin()?;
        self.retry_quarantine_admitted(&mut opportunity, trigger)
            .await
    }
    /// Uses the original receive allowance; no second lease or budget is minted.
    pub(crate) async fn retry_quarantine_admitted(
        &mut self,
        opportunity: &mut FetchOpportunity,
        trigger: QuarantineTrigger,
    ) -> Result<QuarantineRetryReport, FetchError> {
        if opportunity.account() != self.account {
            return Err(FetchError::Identity);
        }
        let deadline = opportunity.deadline();
        let lease = opportunity.lease();
        let now =
            (self.clock)().ok_or(MailboxError::InvalidInput("quarantine clock unavailable"))?;
        let after = self.quarantine.cursor(trigger).clone();
        let mut report = QuarantineRetryReport {
            scanned: 0,
            bytes: 0,
            reevaluated: 0,
            issues: Vec::new(),
            more: false,
            stop: QuarantineRetryStop::Idle,
            next_retry_ms: None,
        };
        let reservation = match opportunity.reserve_local() {
            Ok(reservation) => reservation,
            Err(FetchError::Budget) => {
                report.stop = QuarantineRetryStop::Items;
                report.more = true;
                return Ok(report);
            }
            Err(FetchError::Deadline) => {
                report.stop = QuarantineRetryStop::Deadline;
                report.more = true;
                return Ok(report);
            }
            Err(error) => return Err(error),
        };
        let (item_limit, byte_limit) = reservation.limits();
        let page = match tokio::time::timeout_at(
            deadline,
            self.blocking(lease.clone(), move |store, account| {
                store.mailbox().claim_quarantine_page(
                    account,
                    now,
                    after.as_ref(),
                    trigger,
                    item_limit,
                    byte_limit,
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
        opportunity.settle_local(reservation, page.scanned, page.bytes)?;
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
        report.next_retry_ms = page.next_retry_ms;
        *self.quarantine.cursor(trigger) = page.next;
        if page.more {
            report.stop = if page.scanned >= item_limit {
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
