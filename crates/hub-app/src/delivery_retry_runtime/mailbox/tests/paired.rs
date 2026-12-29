//! Installed paired slots complete once and retain the retry owner's existing backoff.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::service_test_support::{ACCOUNT_PASSWORD, CurrentService};
use hub_crypto::VaultPassword;
use std::sync::atomic::Ordering;

#[tokio::test]
async fn deferred_setup_rearms_on_recovery_but_not_ordinary_wakes_or_foreground_ticks() {
    let service = CurrentService::new(None).await;
    let (_dir, app, node) = service.account().await;
    let account = node.identity().account_id();
    let device = node.shared_signing_device();
    let mut cursor = MailboxRetryCursor {
        account: Some(account),
        root_setup_failures: 8,
        ..Default::default()
    };
    for recovery in [false, true, false, true] {
        cursor.root_setup_failures = 8;
        cursor.root_setup_after = Some(Instant::now() + Duration::from_secs(3_600));
        if recovery {
            app.set_mailbox_foreground(false);
            app.set_mailbox_foreground(true);
        } else {
            app.set_mailbox_foreground(true);
            app.signal_mailbox_work(account);
        }
        cursor.phase = Phase::Incoming;
        (cursor, _) = cursor
            .resume(
                Arc::clone(&app),
                node.endpoint().clone(),
                account,
                Arc::clone(&device),
                MailboxTurn::Cycle,
            )
            .await;
        assert_eq!(cursor.root_setup_failures, if recovery { 0 } else { 8 });
    }
    cursor.root_setup_failures = 8;
    app.recover_mailbox_setup(account);
    cursor.phase = Phase::Incoming;
    let (cursor, _) = cursor
        .resume(
            Arc::clone(&app),
            node.endpoint().clone(),
            account,
            device,
            MailboxTurn::Cycle,
        )
        .await;
    assert_eq!(cursor.root_setup_failures, 0);
    node.shutdown().await;
    service.shutdown().await;
}

#[tokio::test]
async fn pending_paired_slots_back_off_and_successful_resumes_do_no_connection_work() {
    let mut service = CurrentService::new(None).await;
    let (_owner_dir, owner, owner_node) = service.account().await;
    let (_paired_dir, app, device) =
        crate::paired_account_test_support::join(&owner, &VaultPassword::new(ACCOUNT_PASSWORD))
            .await;
    owner_node.shutdown().await;
    service.configure(&app);
    let node = app
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.lookup(node.endpoint());
    let account = node.identity().account_id();
    assert!(
        app.store()
            .pairing_bootstraps()
            .get(account)
            .unwrap()
            .unwrap()
            .bundle
            .account_route
            .is_some(),
        "fixture carries approved mailbox targets"
    );
    let resources = app.mailbox_resources.get(account).unwrap();
    assert!(!resources.paired_slots_ready.load(Ordering::Acquire));
    service.pause().await;
    let (mut cursor, _) = MailboxRetryCursor {
        account: Some(account),
        phase: Phase::Incoming,
        ..Default::default()
    }
    .resume(
        Arc::clone(&app),
        node.endpoint().clone(),
        account,
        Arc::clone(&device),
        MailboxTurn::Cycle,
    )
    .await;
    assert_eq!(cursor.root_setup_failures, 1);
    let retry_at = cursor.root_setup_after.unwrap();
    assert!(retry_at > Instant::now());
    assert!(!resources.paired_slots_ready.load(Ordering::Acquire));
    service.resume().await;
    for due in [false, true] {
        if due {
            tokio::time::sleep_until(retry_at).await;
            let installed = crate::mailbox::enrollment::resume_foreground(
                &app,
                node.endpoint(),
                account,
                &device,
            )
            .await;
            assert!(installed.is_ok(), "paired slot recovery: {installed:?}");
        }
        cursor.phase = Phase::Incoming;
        (cursor, _) = cursor
            .resume(
                Arc::clone(&app),
                node.endpoint().clone(),
                account,
                Arc::clone(&device),
                MailboxTurn::Cycle,
            )
            .await;
        assert_eq!(resources.paired_slots_ready.load(Ordering::Acquire), due);
        assert_eq!(cursor.root_setup_failures, u8::from(!due));
        if !due {
            assert_eq!(cursor.root_setup_after, Some(retry_at));
        }
    }
    // A connection requires the fetch flight; a completed resume must not even queue for it.
    let held = resources.fetch.begin_wait().await.unwrap();
    tokio::time::timeout(
        Duration::from_millis(100),
        crate::mailbox::enrollment::resume_foreground(&app, node.endpoint(), account, &device),
    )
    .await
    .unwrap()
    .unwrap();
    drop(held);
    node.shutdown().await;
    service.shutdown().await;
}
