//! Startup transport failures must not wait for a periodic backstop or another wake.
use super::*;

#[tokio::test(start_paused = true)]
async fn foreground_startup_retries_a_transient_failure_then_stays_idle() {
    let work = Work::new(false);
    work.failures.store(1, Ordering::SeqCst);
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_secs(1)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    tokio::time::advance(Duration::from_secs(3600)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn transient_network_retries_are_finite_and_background_phones_do_not_poll() {
    for foreground in [true, false] {
        let work = Work::new(false);
        work.failures.store(100, Ordering::SeqCst);
        work.foreground.store(foreground, Ordering::SeqCst);
        let mut runtime = MailboxPollRuntime::spawn_work(
            Arc::clone(&work),
            MailboxPollRuntimeConfig {
                schedule: MailboxFetchSchedule::Phone,
            },
        )
        .unwrap();
        runtime.wait_startup().await.unwrap();
        settle().await;
        for _ in 0..10 {
            tokio::time::advance(Duration::from_secs(1)).await;
            settle().await;
        }
        let expected = if foreground { 8 } else { 1 };
        assert_eq!(work.calls.load(Ordering::SeqCst), expected);
        tokio::time::advance(Duration::from_secs(3600)).await;
        settle().await;
        assert_eq!(work.calls.load(Ordering::SeqCst), expected);
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn a_source_retry_hint_schedules_network_work_without_a_local_due_turn() {
    let work = Work::new(false);
    work.network_retry_after_ms.store(5000, Ordering::SeqCst);
    let mut runtime = MailboxPollRuntime::spawn_work(
        Arc::clone(&work),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    settle().await;
    tokio::time::advance(Duration::from_millis(4999)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        runtime.subscribe().borrow().unwrap().trigger,
        MailboxPollTrigger::Startup
    );
    tokio::time::advance(Duration::from_secs(3600)).await;
    settle().await;
    assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_real_startup_fetch_recovers_after_the_store_returns_without_another_wake() {
    use crate::service_test_support::CurrentService;
    let mut service = CurrentService::new(None).await;
    let (_directory, app, node) = service.account().await;
    service.pause().await;
    let inbox = Arc::new(MailboxInbox::new(
        Arc::clone(&app),
        node.identity().account_id(),
        node.shared_signing_device(),
    ));
    let mut runtime = MailboxPollRuntime::spawn(
        inbox,
        node.endpoint().clone(),
        MailboxPollRuntimeConfig {
            schedule: MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    let mut completed = runtime.subscribe_completions();
    runtime.wait_startup().await.unwrap();
    let failed = tokio::time::timeout(Duration::from_secs(20), completed.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        failed.outcome,
        MailboxPollRuntimeOutcome::Failed(_)
    ));
    service.resume().await;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let snapshot = completed.recv().await.unwrap();
            if let MailboxPollRuntimeOutcome::Completed(report) = snapshot.outcome {
                assert_eq!(report.stores_connected, 1);
                break;
            }
        }
    })
    .await
    .expect("startup recovery must not require the five-minute backstop");
    runtime.shutdown().await.unwrap();
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    service.shutdown().await;
}
