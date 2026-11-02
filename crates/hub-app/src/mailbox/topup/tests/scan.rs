//! A damaged local source, immutable binding or checkpoint cannot abort later Quit work.

use super::*;
use hub_core::{bounded::BoundedVec, codec::CanonicalBytes, mailbox::copy::Wake};

#[tokio::test(start_paused = true)]
async fn bad_evidence_does_not_hide_the_next_valid_topup() {
    let mut io = io(2);
    io.bad_evidence = Some(io.rows[0].logical_id);
    let report = run_quit_topup(&mut io).await.unwrap();
    assert_eq!(report.scanned, 2);
    assert_eq!(report.scan_issues.len(), 1);
    assert_eq!(report.committed, 1);
}

#[tokio::test(start_paused = true)]
async fn conflicting_header_does_not_hide_the_next_valid_topup() {
    let mut io = io(2);
    let mut destinations = io.rows[0].destinations.as_slice().to_vec();
    let mut secondary = destinations[1].decode().unwrap();
    let mut header = secondary.header.unwrap().decode().unwrap();
    header.wake = Wake::MESSAGE;
    secondary.header = Some(CanonicalBytes::from_value(&header).unwrap());
    destinations[1] = CanonicalBytes::from_value(&secondary).unwrap();
    io.rows[0].destinations = BoundedVec::new(destinations).unwrap();
    let report = run_quit_topup(&mut io).await.unwrap();
    assert_eq!(report.scan_issues.len(), 1);
    assert_eq!(report.committed, 1);
}

#[tokio::test(start_paused = true)]
async fn conflicting_checkpoint_does_not_hide_the_next_valid_topup() {
    let mut io = io(2);
    io.bad_checkpoint = Some(io.rows[0].logical_id);
    let report = run_quit_topup(&mut io).await.unwrap();
    assert_eq!(report.scan_issues.len(), 1);
    assert_eq!(report.checkpointed, 1);
    assert_eq!(report.committed, 1);
}
