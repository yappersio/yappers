use std::{sync::Arc, time::Duration};

use hub_app::{
    DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError,
    DeliveryRetryTrigger, HubApp, RetryPolicy,
};
use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};

#[tokio::test]
async fn retry_runtime_ticks_and_shuts_down_cleanly() {
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[211; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let mut runtime = DeliveryRetryRuntime::spawn_generic_only(
        app,
        endpoint.clone(),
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
    endpoint.close().await;
}
