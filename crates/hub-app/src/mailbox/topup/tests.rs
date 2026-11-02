//! Quit includes scanning and durable checkpoints in the same finite stopwatch.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use hub_core::ids::DeliveryId;
use hub_store::mailbox::send_intent::SendPage;
use std::time::Duration;
mod scan;

fn row() -> ClientSendRow {
    crate::mailbox::send::tests::row(true)
}
fn evidence(row: &ClientSendRow) -> TopUpEvidence {
    TopUpEvidence {
        held: true,
        source_revision: row.source_revision,
        target_manifest: row.target_manifest,
        siblings: SiblingPossession::Unknown,
    }
}

#[test]
fn only_current_held_sources_with_unconfirmed_siblings_are_eligible() {
    let row = row();
    let mut window = TopUpWindow::new(100);
    let valid = evidence(&row);
    for changed in [
        TopUpEvidence {
            held: false,
            ..valid
        },
        TopUpEvidence {
            source_revision: 99,
            ..valid
        },
        TopUpEvidence {
            target_manifest: [99; 32],
            ..valid
        },
        TopUpEvidence {
            siblings: SiblingPossession::Complete,
            ..valid
        },
    ] {
        assert!(window.consider(&row, changed, 100, 6000).unwrap().is_none());
    }
    let selected = window.consider(&row, valid, 100, 6000).unwrap().unwrap();
    assert_eq!(
        selected.store,
        hub_core::mailbox::ids::StoreId::from_bytes([2; 16])
    );
    assert_eq!(selected.not_after, row.not_after.unwrap());
    assert!(window.consider(&row, valid, 100, 6000).unwrap().is_none());
}

#[test]
fn sixty_fourth_selection_keeps_its_remaining_network_time_and_sixty_fifth_is_refused() {
    let mut window = TopUpWindow::new(100);
    for n in 1..=64 {
        let mut row = row();
        row.logical_id = DeliveryId::from_bytes([n; 16]);
        assert!(
            window
                .consider(&row, evidence(&row), 200, 6000)
                .unwrap()
                .is_some()
        );
    }
    assert_eq!(window.remaining(200), 2900);
    let mut extra = row();
    extra.logical_id = DeliveryId::from_bytes([65; 16]);
    assert!(
        window
            .consider(&extra, evidence(&extra), 200, 6000)
            .unwrap()
            .is_none()
    );
    assert_eq!(window.remaining(3100), 0);
    assert_eq!(window.remaining(99), 0);
}

struct Io {
    bad_evidence: Option<DeliveryId>,
    bad_checkpoint: Option<DeliveryId>,
    rows: Vec<ClientSendRow>,
    scan_delay: Duration,
    checkpoint_delay: Duration,
    attempt_delay: Duration,
    persisted: usize,
    attempts: usize,
}
impl TopUpIo for Io {
    fn corrected_now_ms(&self) -> MailboxResult<u64> {
        Ok(6000)
    }
    async fn scan(
        &mut self,
        _after: Option<&hub_store::mailbox::MailboxScanCursor>,
        limit: usize,
    ) -> MailboxResult<SendPage> {
        tokio::time::sleep(self.scan_delay).await;
        assert!(self.rows.len() <= limit);
        Ok(SendPage {
            scanned: self.rows.len(),
            rows: std::mem::take(&mut self.rows),
            unsupported: vec![],
            issues: vec![],
            bytes: 0,
            next: None,
            more: false,
        })
    }
    async fn evidence(&mut self, row: &ClientSendRow) -> MailboxResult<TopUpEvidence> {
        if self.bad_evidence == Some(row.logical_id) {
            return Err(MailboxError::ImmutableConflict);
        }
        Ok(evidence(row))
    }
    async fn checkpoint(&mut self, candidate: TopUpCandidate) -> MailboxResult<()> {
        if self.bad_checkpoint == Some(candidate.key.logical_id) {
            return Err(MailboxError::Conflict);
        }
        tokio::time::sleep(self.checkpoint_delay).await;
        self.persisted += 1;
        Ok(())
    }
    async fn attempt(
        &mut self,
        _candidate: TopUpCandidate,
    ) -> Result<bool, hub_net::protocols::mailbox::ClientError> {
        assert!(self.persisted > self.attempts);
        self.attempts += 1;
        tokio::time::sleep(self.attempt_delay).await;
        Ok(true)
    }
}
fn io(count: u8) -> Io {
    Io {
        bad_evidence: None,
        bad_checkpoint: None,
        rows: (1..=count)
            .map(|n| {
                let mut value = row();
                value.logical_id = DeliveryId::from_bytes([n; 16]);
                value
            })
            .collect(),
        scan_delay: Duration::ZERO,
        checkpoint_delay: Duration::ZERO,
        attempt_delay: Duration::ZERO,
        persisted: 0,
        attempts: 0,
    }
}

#[tokio::test(start_paused = true)]
async fn selection_and_persistence_both_consume_the_original_three_second_window() {
    let mut io = io(1);
    io.scan_delay = Duration::from_secs(2);
    io.checkpoint_delay = Duration::from_secs(2);
    let began = tokio::time::Instant::now();
    let report = run_quit_topup(&mut io).await.unwrap();
    assert_eq!(began.elapsed(), Duration::from_secs(3));
    assert_eq!(report.stop, TopUpStop::Deadline);
    assert_eq!(report.selected, 1);
    assert_eq!(report.checkpointed, 0);
    assert_eq!(io.attempts, 0);
}

#[tokio::test(start_paused = true)]
async fn network_timeout_keeps_the_durable_checkpoint_and_does_not_renew_any_candidate() {
    let mut io = io(1);
    io.checkpoint_delay = Duration::from_secs(1);
    io.attempt_delay = Duration::from_secs(4);
    let began = tokio::time::Instant::now();
    let report = run_quit_topup(&mut io).await.unwrap();
    assert_eq!(began.elapsed(), Duration::from_secs(3));
    assert_eq!(report.stop, TopUpStop::Deadline);
    assert_eq!(report.checkpointed, 1);
    assert_eq!(report.attempted, 1);
    assert_eq!(report.committed, 0);
    assert_eq!(io.persisted, 1);
}

#[tokio::test(start_paused = true)]
async fn all_sixty_four_selected_candidates_can_checkpoint_and_attempt() {
    let mut io = io(64);
    let report = run_quit_topup(&mut io).await.unwrap();
    assert_eq!(report.stop, TopUpStop::Items);
    assert_eq!(report.scanned, 64);
    assert_eq!(report.selected, 64);
    assert_eq!(report.checkpointed, 64);
    assert_eq!(report.attempted, 64);
    assert_eq!(report.committed, 64);
}
