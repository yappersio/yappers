//! Account contention is exercised through the production inbox, not a lease-only fixture.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_store::mailbox::test_support::Fixture;

/// A wall-clock jump is not an authenticated empty final read: only the reply may stop the dial,
/// so a still-retained copy is never marked completed by elapsed time alone.
#[test]
fn a_closed_store_is_dialed_until_an_authenticated_empty_read_completes_it() {
    assert!(closed_read_needs_dial(false));
    assert!(!closed_read_needs_dial(true));
}

#[tokio::test]
async fn stopping_an_idle_receiver_never_waits_for_another_owners_network_turn() {
    let f = Fixture::new();
    let account = f.local.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let resources = app.mailbox_resources.get(account).unwrap();
    let _flight = resources.fetch.begin().unwrap();
    let _setup = resources.setup.clone().acquire_many_owned(2).await.unwrap();
    let receiver = AccountMailboxFetch::new(app, account, Arc::new(f.local.device));
    timeout_at(
        Instant::now() + std::time::Duration::from_millis(100),
        receiver.settle_blocking(),
    )
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn receiver_stop_waits_for_its_own_detached_lease_but_not_later_owners() {
    let f = Fixture::new();
    let account = f.local.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let resources = app.mailbox_resources.get(account).unwrap();
    let turn = resources.fetch.begin().unwrap();
    let detached = turn.lease();
    let mut receiver = AccountMailboxFetch::new(app, account, Arc::new(f.local.device));
    receiver.blocking_completion = Some(detached.completion());
    drop(turn);
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(10),
            receiver.settle_blocking()
        )
        .await
        .is_err()
    );
    drop(detached);
    let _later = resources.fetch.begin().unwrap();
    tokio::time::timeout(
        std::time::Duration::from_millis(100),
        receiver.settle_blocking(),
    )
    .await
    .unwrap()
    .unwrap();
}

async fn fixture() -> (Fixture, hub_net::IrohEndpoint) {
    let f = Fixture::new();
    let endpoint = hub_net::EndpointConfig::new(
        iroh::SecretKey::from_bytes(&f.local.endpoint.to_bytes()),
        hub_net::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    (f, endpoint)
}
#[tokio::test]
async fn inbox_waits_for_another_account_worker_then_runs_the_original_trigger() {
    let (f, endpoint) = fixture().await;
    let account = f.local.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let resources = app.mailbox_resources.get(account).unwrap();
    let held = resources.fetch.begin().unwrap();
    let inbox = crate::MailboxInbox::new(Arc::clone(&app), account, Arc::new(f.local.device));
    let worker_endpoint = endpoint.clone();
    let worker = tokio::spawn(async move { inbox.fetch(&worker_endpoint).await });
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert!(
        !worker.is_finished(),
        "the original trigger waits instead of returning Busy"
    );
    drop(held);
    let report = tokio::time::timeout(std::time::Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(report.issues, 0);
    assert!(resources.fetch.begin().is_ok());
    endpoint.close().await;
}

#[tokio::test]
async fn native_foreground_edge_reaches_the_running_receive_actor_without_a_catalog_change() {
    let (f, endpoint) = fixture().await;
    let account = f.local.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let inbox = Arc::new(crate::MailboxInbox::new(
        Arc::clone(&app),
        account,
        Arc::new(f.local.device),
    ));
    let mut runtime = crate::MailboxPollRuntime::spawn(
        inbox,
        endpoint.clone(),
        crate::MailboxPollRuntimeConfig {
            schedule: crate::MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    let mut completions = runtime.subscribe_completions();
    runtime.wait_startup().await.unwrap();
    let startup = tokio::time::timeout(std::time::Duration::from_secs(5), completions.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(startup.trigger, crate::MailboxPollTrigger::Startup);
    app.set_mailbox_foreground(false);
    app.set_mailbox_foreground(true);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if completions.recv().await.unwrap().trigger == crate::MailboxPollTrigger::Foreground {
                break;
            }
        }
    })
    .await
    .unwrap();
    runtime.shutdown().await.unwrap();
    endpoint.close().await;
}

#[tokio::test]
async fn receive_shutdown_joins_admitted_blocking_maintenance_before_reopening_the_store() {
    let (f, endpoint) = fixture().await;
    let path = f.directory.path().to_path_buf();
    let account = f.local.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let resources = app.mailbox_resources.get(account).unwrap();
    let writer = hub_store::mailbox::test_support::hold_test_writer(app.store()).unwrap();
    let inbox = Arc::new(crate::MailboxInbox::new(
        Arc::clone(&app),
        account,
        Arc::new(f.local.device),
    ));
    let mut runtime = crate::MailboxPollRuntime::spawn(
        Arc::clone(&inbox),
        endpoint.clone(),
        crate::MailboxPollRuntimeConfig {
            schedule: crate::MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while resources.fetch.begin().is_ok() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut stopped = Box::pin(runtime.shutdown());
    assert!(
        !tokio::select! {
            _ = stopped.as_mut() => true,
            _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => false,
        },
        "shutdown cannot claim that an admitted writer has joined while it is blocked"
    );
    drop(writer);
    stopped.await.unwrap();
    drop(inbox);
    endpoint.close().await;
    let weak = Arc::downgrade(&app);
    drop(app);
    assert_eq!(weak.strong_count(), 0);
    let reopened = crate::HubApp::open(Some(&path)).unwrap();
    assert_eq!(
        reopened
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id(),
        account
    );
}
