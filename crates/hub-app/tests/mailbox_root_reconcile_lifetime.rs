//! Temporary outages slow down under R13. Cancelling ends the credential owner's retries.
//! Actual vaults and LocalOnly endpoints are used; the empty catalog permits no server dial.
use hub_app::{AccountRestorePhase, AccountRestoreRuntime};
use hub_crypto::VaultPassword;
use hub_net::{EndpointMode, mailbox_catalog::MailboxCatalog};
use std::{sync::Arc, time::Duration};
#[path = "support/current_account.rs"]
#[allow(
    dead_code,
    reason = "shared fixture also serves request and discovery integration tests"
)]
mod current_account;

#[tokio::test]
async fn unavailable_root_reconciliation_has_a_terminal_incomplete_state() {
    let account = current_account::Account::new(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        171,
    );
    account
        .app
        .configure_mailbox_catalog(MailboxCatalog::default())
        .unwrap();
    let runtime = AccountRestoreRuntime::start_root_reconcile_with_password(
        Arc::clone(&account.app),
        EndpointMode::LocalOnly,
        VaultPassword::new("current-first-contact-fixture"),
        hub_core::time::unix_now_ms_saturating(),
    )
    .await
    .unwrap();
    let mut status = runtime.subscribe();
    // Cross the twelfth failure, then exercise one actual slow retry.
    for attempt in 1..=13 {
        loop {
            let observed = status.borrow_and_update().clone();
            if !observed.retrying || observed.phase == AccountRestorePhase::Incomplete {
                break;
            }
            tokio::time::timeout(Duration::from_secs(5), status.changed())
                .await
                .unwrap()
                .unwrap();
        }
        let delay = {
            let observed = status.borrow();
            assert!(
                observed.retrying,
                "temporary failure {attempt}: {observed:?}"
            );
            assert_eq!(observed.phase, AccountRestorePhase::Incomplete);
            assert!(observed.reason.is_some());
            observed
                .retry_at_ms
                .unwrap()
                .saturating_sub(hub_core::time::unix_now_ms_saturating())
        };
        if attempt >= 12 {
            assert!(
                (890_000..=900_000).contains(&delay),
                "slow retry: {delay} ms"
            );
        } else {
            assert!(delay <= 300_000);
        }
        if attempt == 13 {
            break;
        }
        let previous = status.borrow().attempt_generation;
        // Advance only the backoff. Socket and blocking work run on real time;
        // a CPU scheduling race must not masquerade as an exhausted retry owner.
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(if attempt == 12 { 901 } else { 301 })).await;
        tokio::time::resume();
        loop {
            let observed = status.borrow_and_update().clone();
            if !observed.retrying || observed.attempt_generation != previous {
                break;
            }
            tokio::time::timeout(Duration::from_secs(5), status.changed())
                .await
                .unwrap()
                .unwrap();
        }
    }
    let generation = runtime.owner_generation();
    runtime.shutdown().await.unwrap();
    let ended = status.borrow().clone();
    assert_eq!(ended.phase, AccountRestorePhase::Incomplete);
    assert!(
        !ended.retrying,
        "a stopped root owner cannot keep retrying: {ended:?}"
    );
    assert_eq!(ended.retry_at_ms, None);
    assert!(ended.reason.is_some());
    let retry = AccountRestoreRuntime::start_root_reconcile_with_password(
        Arc::clone(&account.app),
        EndpointMode::LocalOnly,
        VaultPassword::new("current-first-contact-fixture"),
        hub_core::time::unix_now_ms_saturating(),
    )
    .await
    .unwrap();
    assert!(retry.owner_generation() > generation);
    assert!(
        retry.status().retrying,
        "an explicit retry can own a fresh attempt"
    );
    retry.shutdown().await.unwrap();
}
