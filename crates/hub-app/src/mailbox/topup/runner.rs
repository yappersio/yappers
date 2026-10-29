//! One finite Quit deadline covers selection, checkpointing and secondary network attempts.

use super::*;
use hub_net::protocols::mailbox::ClientError;
use hub_store::mailbox::{
    MailboxScanCursor,
    send_intent::{
        MAX_SEND_FROZEN_ITEMS, MAX_SEND_PAGE, MAX_SEND_SCAN_BYTES, SendPage, SendScanIssue,
        SendScanIssueKind,
    },
};
use std::{future::Future, time::Duration};
use tokio::time::{Instant, timeout_at};

/// Existing lifecycle adapters provide bounded storage and authenticated transport work.
pub trait TopUpIo: Send {
    /// Corrected wall time used for immutable expiry decisions, not the Quit stopwatch.
    fn corrected_now_ms(&self) -> MailboxResult<u64>;
    /// Reads one oldest-first own-history page, scanning at most `limit` index rows.
    fn scan(
        &mut self,
        after: Option<&MailboxScanCursor>,
        limit: usize,
    ) -> impl Future<Output = MailboxResult<SendPage>> + Send;
    /// Reads actual current held-history and sibling possession evidence.
    fn evidence(
        &mut self,
        row: &ClientSendRow,
    ) -> impl Future<Output = MailboxResult<TopUpEvidence>> + Send;
    /// Rechecks and durably marks S soft work before any network starts. A cancelled
    /// blocking waiter may finish its checkpoint, but must never start networking.
    fn checkpoint(
        &mut self,
        candidate: TopUpCandidate,
    ) -> impl Future<Output = MailboxResult<()>> + Send;
    /// Attempts only the named original S copy, preserving bytes/deadline. Persist
    /// its evidence before returning true for committed; false is no custody claim.
    fn attempt(
        &mut self,
        candidate: TopUpCandidate,
    ) -> impl Future<Output = Result<bool, ClientError>> + Send;
}

/// Finite reason the explicit Quit opportunity stopped; no polling is scheduled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopUpStop {
    /// The bounded candidate index was exhausted.
    Idle,
    /// Sixty-four distinct eligible candidates were selected.
    Items,
    /// The shared material pool's maximum candidate count was scanned.
    ScanBound,
    /// Three seconds elapsed across all selection, persistence and network work.
    Deadline,
}

/// Bounded observations; only a committed result is positive store custody.
#[derive(Debug)]
pub struct TopUpReport {
    /// Index rows inspected, including unsupported rows.
    pub scanned: usize,
    /// Distinct eligible transport candidates selected, at most 64.
    pub selected: usize,
    /// Secondary work durably checkpointed before network attempts.
    pub checkpointed: usize,
    /// Network attempts started before the shared deadline.
    pub attempted: usize,
    /// Positive store commitments whose evidence was durably recorded.
    pub committed: usize,
    /// Typed per-candidate transport failures, at most 64, retained for reconciliation.
    pub failures: Vec<(SendKey, ClientError)>,
    /// First 64 scoped scan issues; additional damaged rows still count against the scan limit.
    pub scan_issues: Vec<SendScanIssue>,
    /// Why no further action was started.
    pub stop: TopUpStop,
}

/// Runs one bounded Quit opportunity starting its clock before the first scan.
/// A timeout leaves already committed S checkpoints available to normal startup
/// scheduling; it never creates a fresh identity, seal, timestamp or deadline.
pub async fn run_quit_topup(io: &mut impl TopUpIo) -> MailboxResult<TopUpReport> {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(QUIT_TOPUP_MS);
    let mut report = TopUpReport {
        scanned: 0,
        selected: 0,
        checkpointed: 0,
        attempted: 0,
        committed: 0,
        failures: Vec::new(),
        scan_issues: Vec::new(),
        stop: TopUpStop::Idle,
    };
    match timeout_at(deadline, run(io, started, deadline, &mut report)).await {
        Ok(result) => result?,
        Err(_) => report.stop = TopUpStop::Deadline,
    }
    Ok(report)
}

async fn run(
    io: &mut impl TopUpIo,
    started: Instant,
    deadline: Instant,
    report: &mut TopUpReport,
) -> MailboxResult<()> {
    let mut window = TopUpWindow::new(0);
    let mut after: Option<MailboxScanCursor> = None;
    loop {
        if Instant::now() >= deadline {
            report.stop = TopUpStop::Deadline;
            return Ok(());
        }
        let remaining = usize::try_from(MAX_SEND_FROZEN_ITEMS)
            .map_err(|_| MailboxError::Integrity("top-up scan bound"))?
            .saturating_sub(report.scanned);
        if remaining == 0 {
            report.stop = TopUpStop::ScanBound;
            return Ok(());
        }
        let page = io
            .scan(after.as_ref(), remaining.min(MAX_SEND_PAGE))
            .await?;
        let scanned = page.scanned;
        if scanned > remaining.min(MAX_SEND_PAGE)
            || page.rows.len().saturating_add(page.unsupported.len()) > scanned
            || page.issues.len() > scanned
            || page.bytes > MAX_SEND_SCAN_BYTES
            || page.more && scanned == 0
            || page.more
                && page
                    .next
                    .as_ref()
                    .is_none_or(|next| after.as_ref().is_some_and(|old| !next.advances(old)))
        {
            return Err(MailboxError::Integrity("top-up cursor did not advance"));
        }
        report.scanned += scanned;
        report.scan_issues.extend(
            page.issues
                .into_iter()
                .take(MAX_SEND_PAGE.saturating_sub(report.scan_issues.len())),
        );
        for row in page.rows {
            if report.selected >= QUIT_TOPUP_ITEMS {
                report.stop = TopUpStop::Items;
                return Ok(());
            }
            if Instant::now() >= deadline {
                report.stop = TopUpStop::Deadline;
                return Ok(());
            }
            let evidence = match io.evidence(&row).await {
                Ok(evidence) => evidence,
                Err(error) => {
                    row_issue(report, &row, error)?;
                    continue;
                }
            };
            let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let candidate = match window.consider(&row, evidence, elapsed, io.corrected_now_ms()?) {
                Ok(Some(candidate)) => candidate,
                Ok(None) => continue,
                Err(error) => {
                    row_issue(report, &row, error)?;
                    continue;
                }
            };
            report.selected += 1;
            match io.checkpoint(candidate).await {
                Ok(()) => report.checkpointed += 1,
                Err(MailboxError::StateChanged | MailboxError::NotFound) => continue,
                Err(error) => {
                    row_issue(report, &row, error)?;
                    continue;
                }
            }
            if Instant::now() >= deadline {
                report.stop = TopUpStop::Deadline;
                return Ok(());
            }
            report.attempted += 1;
            match io.attempt(candidate).await {
                Ok(true) => report.committed += 1,
                Ok(false) => {}
                Err(error) => report.failures.push((candidate.key, error)),
            }
            if report.selected == QUIT_TOPUP_ITEMS {
                report.stop = TopUpStop::Items;
                return Ok(());
            }
        }
        if !page.more {
            return Ok(());
        }
        after = page.next;
    }
}

fn row_issue(
    report: &mut TopUpReport,
    row: &ClientSendRow,
    error: MailboxError,
) -> MailboxResult<()> {
    let kind = match error {
        error @ MailboxError::Store(_) => return Err(error),
        MailboxError::Unsupported(_)
        | MailboxError::Canonical(hub_core::codec::CanonicalWireError::Unknown(_)) => {
            SendScanIssueKind::Unsupported
        }
        MailboxError::NotFound => SendScanIssueKind::Orphan,
        MailboxError::ImmutableConflict
        | MailboxError::StateChanged
        | MailboxError::Integrity(_) => SendScanIssueKind::Misbound,
        _ => SendScanIssueKind::Invalid,
    };
    if report.scan_issues.len() < MAX_SEND_PAGE {
        report.scan_issues.push(SendScanIssue {
            key: Some(SendKey::of(row)),
            kind,
        });
    }
    Ok(())
}
