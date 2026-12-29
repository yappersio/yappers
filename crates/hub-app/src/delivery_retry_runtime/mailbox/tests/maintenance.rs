//! Cleanup pages continue alone and return to the normal cycle on other work.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::service_test_support::CurrentService;
use hub_core::{
    bounded::BoundedBytes,
    codec::CanonicalBytes,
    mailbox::{
        copy::{Copy as StoredCopy, CopyHeader, SizeClass, Wake},
        ids::{CopyId, GrantId},
    },
};
use hub_store::mailbox::quarantine::EvidencePool;

fn template() -> CanonicalBytes<StoredCopy, 278762> {
    CanonicalBytes::from_value(&StoredCopy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes([3; 32]),
            grant_id: GrantId::from_bytes([2; 16]),
            epoch: 1,
            not_after: 100_000,
            wake: Wake::NONE,
            size_class: SizeClass::KIB_1,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [4; 32],
        ciphertext: BoundedBytes::new(vec![5; 1024]).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

async fn cycle(
    cursor: MailboxRetryCursor,
    app: &Arc<HubApp>,
    endpoint: &hub_net::IrohEndpoint,
    account: AccountId,
    device: &Arc<DeviceKeyBundle>,
    turn: MailboxTurn,
) -> (MailboxRetryCursor, MailboxResumeReport) {
    cursor
        .resume(
            Arc::clone(app),
            endpoint.clone(),
            account,
            Arc::clone(device),
            turn,
        )
        .await
}

#[tokio::test]
async fn cleanup_pages_run_alone_then_normal_cycle_starts_again() {
    let service = CurrentService::new(None).await;
    let (_dir, app, node) = service.account().await;
    let account = node.identity().account_id();
    let device = node.shared_signing_device();
    hub_store::mailbox::test_support::fill_lasting_rows(
        app.store(),
        account,
        device.device_id(),
        5 * 64,
        11 * 64,
    )
    .unwrap();
    let mut cursor = MailboxRetryCursor::default();
    let mut completed = None;
    for _ in 0..3 {
        let (next, report) = cycle(
            cursor,
            &app,
            node.endpoint(),
            account,
            &device,
            MailboxTurn::Cycle,
        )
        .await;
        cursor = next;
        assert!(report.issue.is_none(), "cycle issue: {:?}", report.issue);
        completed = Some(report);
    }
    let mut completed = completed.unwrap();
    assert!(!completed.more, "no request page remains");
    assert_eq!(completed.cleanup, Some(true), "many pages remain");
    let mut cleanup_pages = 0;
    while completed.cleanup == Some(true) {
        let (next, report) = cycle(
            cursor,
            &app,
            node.endpoint(),
            account,
            &device,
            MailboxTurn::Cleanup,
        )
        .await;
        cursor = next;
        completed = report;
        assert!(
            completed.issue.is_none(),
            "cleanup issue: {:?}",
            completed.issue
        );
        assert!(!completed.more, "a cleanup turn asks for no normal cycle");
        assert!(
            completed.retry_in.is_none(),
            "a cleanup turn changes no cycle deadline"
        );
        cleanup_pages += 1;
        assert!(cleanup_pages <= 100, "cleanup sweep did not end");
    }
    assert_eq!(completed.cleanup, Some(false));
    assert!(
        cleanup_pages >= 10,
        "the remaining pages ran alone: {cleanup_pages}"
    );
    assert_eq!(cursor.turns.requests, 1);
    assert_eq!(cursor.turns.sends, 1);
    assert_eq!(cursor.turns.incoming, 1);
    assert_eq!(cursor.turns.cleanup, cleanup_pages);
    node.shutdown().await;
    service.shutdown().await;
}

#[tokio::test]
async fn cleanup_pages_still_reclaim_expired_rows() {
    let service = CurrentService::new(None).await;
    let (_dir, app, node) = service.account().await;
    let account = node.identity().account_id();
    let device = node.shared_signing_device();
    let template = template();
    let per_pool = 192;
    let pools = hub_store::mailbox::test_support::fill_expired_rows(
        app.store(),
        account,
        device.device_id(),
        &template,
        per_pool,
    )
    .unwrap();
    assert!(pools.iter().all(|count| *count >= per_pool as usize));
    let max_rows = pools.iter().copied().max().unwrap_or(0);
    let mut cursor = MailboxRetryCursor::default();
    let mut finished = false;
    for _ in 0..(max_rows / 64 + 8) {
        let (next, report) = cycle(
            cursor,
            &app,
            node.endpoint(),
            account,
            &device,
            MailboxTurn::Cleanup,
        )
        .await;
        cursor = next;
        assert!(report.issue.is_none(), "cleanup issue: {:?}", report.issue);
        if report.cleanup == Some(false) {
            finished = true;
            break;
        }
    }
    assert!(finished, "cleanup sweep did not end");
    assert_eq!(cursor.turns.requests, 0);
    assert_eq!(cursor.turns.sends, 0);
    assert_eq!(cursor.turns.incoming, 0);
    let now = hub_core::time::unix_now_ms_saturating();
    let repo = app.store().mailbox();
    assert_eq!(
        repo.cleanup_receive(account, now, Default::default())
            .unwrap()
            .scanned,
        0
    );
    assert_eq!(
        repo.cleanup_receipt_intents(account, now, None)
            .unwrap()
            .scanned,
        0
    );
    assert_eq!(
        repo.cleanup_request_events(account, now, Default::default())
            .unwrap()
            .scanned,
        0
    );
    for pool in [
        EvidencePool::Contact,
        EvidencePool::Requests,
        EvidencePool::Fetch,
    ] {
        assert_eq!(
            repo.cleanup_receive_evidence(account, pool, now, None)
                .unwrap()
                .scanned,
            0,
            "pool {pool:?} remained"
        );
    }
    assert_eq!(repo.retire_sends(account, now, None).unwrap().scanned, 0);
    node.shutdown().await;
    service.shutdown().await;
}
