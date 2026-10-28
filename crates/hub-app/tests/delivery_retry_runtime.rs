//! The actual device-owned retry actor ticks and closes without peer routes or packets.
use std::{sync::Arc, time::Duration};

use hub_app::{
    DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError,
    DeliveryRetryTrigger, RetryPolicy,
};
use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};
#[path = "support/current_account.rs"]
#[allow(
    dead_code,
    reason = "shared real-account fixture also serves consent and discovery tests"
)]
mod current_account;

#[tokio::test]
async fn retry_runtime_ticks_and_shuts_down_cleanly() {
    let account = current_account::Account::new(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        111,
    );
    let node = account
        .app
        .unlock_local_device_password(
            &hub_crypto::VaultPassword::new("current-first-contact-fixture"),
            1000,
        )
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let mut runtime = DeliveryRetryRuntime::spawn(
        Arc::clone(&account.app),
        node.endpoint().clone(),
        node.shared_signing_device(),
        Vec::new(),
        DeliveryRetryRuntimeConfig::new(
            Duration::from_millis(10),
            10,
            RetryPolicy::new(1, 10).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let startup = runtime.wait_startup().await.unwrap();
    assert_eq!(startup.routes_considered, 0);
    assert!(matches!(
        runtime.wait_startup().await,
        Err(DeliveryRetryRuntimeError::StartupAlreadyObserved)
    ));
    let mut snapshots = runtime.subscribe();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            snapshots.changed().await.unwrap();
            let Some(snapshot) = *snapshots.borrow() else {
                continue;
            };
            if snapshot.trigger == DeliveryRetryTrigger::Interval {
                break;
            }
        }
    })
    .await
    .unwrap();

    runtime.shutdown().await.unwrap();
    node.shutdown().await;
}

#[tokio::test]
async fn retry_owner_refuses_another_device_or_endpoint_before_starting_work() {
    let account = current_account::Account::new(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        121,
    );
    let other = current_account::Account::new(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
        131,
    );
    let node = account
        .app
        .unlock_local_device_password(
            &hub_crypto::VaultPassword::new("current-first-contact-fixture"),
            1000,
        )
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let wrong_device = DeliveryRetryRuntime::spawn(
        Arc::clone(&account.app),
        node.endpoint().clone(),
        Arc::clone(&other.device),
        Vec::new(),
        DeliveryRetryRuntimeConfig::default(),
    );
    assert!(matches!(
        wrong_device,
        Err(DeliveryRetryRuntimeError::InvalidRoute)
    ));
    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[212; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let wrong_endpoint = DeliveryRetryRuntime::spawn(
        Arc::clone(&account.app),
        endpoint.clone(),
        node.shared_signing_device(),
        Vec::new(),
        DeliveryRetryRuntimeConfig::default(),
    );
    assert!(matches!(
        wrong_endpoint,
        Err(DeliveryRetryRuntimeError::InvalidRoute)
    ));
    endpoint.close().await;
    node.shutdown().await;
}
